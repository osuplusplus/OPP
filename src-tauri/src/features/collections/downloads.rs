//! 缺失谱面补齐：核对收藏条目的本地存在性、反查仅有旧 MD5 的条目、
//! 从下载的 .osz 曲包提取精确 MD5 回填条目，并把曲包解压进 osu!stable 的 Songs。

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use futures_util::{StreamExt, stream};
use md5::{Digest, Md5};
use tauri::{AppHandle, State};

use super::{
    CollectionDownloadItem, CollectionEntry, CollectionInstallResult,
    service::{LocalPresenceCacheEntry, cached_local_presence, touch},
    task::{check_collection_cancel, emit_collection_progress},
};
use crate::tools::archive_guard::is_suspicious_compression_ratio;
use crate::{
    domain::Ruleset,
    error::{CommandError, CommandResult},
    features::account::ensure_access_token,
    features::local_analysis::LocalClient,
    state::AppState,
};

// 曲包处理防护上限：数量、单包与累计体积、文件数、压缩比，拦截异常归档与解压炸弹。
// 压缩比阈值与受限拷贝工具由 tools::archive_guard 统一提供（皮肤包、镜像
// 元数据读取共用同一套阈值）。
const MAX_INSTALL_ARCHIVES: usize = 500;
const MAX_ARCHIVE_COMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ARCHIVE_FILES: usize = 10_000;
const MAX_OSU_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_INSTALL_EXPANDED_BYTES: u64 = 1024 * 1024 * 1024;

/// 判定收藏条目是否匹配指定的导入模式范围。
///
/// - `rulesets` 为 `None`、空或已包含全部 4 种模式时视为不限模式；
/// - 条目本身缺少 `ruleset` 元数据（如旧 `collection.db` 中尚未反查的条目）默认保留，
///   避免老数据在按模式补齐时被静默丢弃。
pub(super) fn entry_matches_rulesets(
    entry_ruleset: Option<&str>,
    rulesets: Option<&[Ruleset]>,
) -> bool {
    let Some(selected) = rulesets else {
        return true;
    };
    if selected.is_empty() || selected.len() >= 4 {
        return true;
    }
    let Some(raw) = entry_ruleset
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return true;
    };
    let normalized = if raw.eq_ignore_ascii_case("catch") {
        "fruits"
    } else {
        raw
    };
    selected
        .iter()
        .any(|ruleset| normalized.eq_ignore_ascii_case(&ruleset.to_string()))
}

/// 从 .osz 内 .osu 文件解析出的谱面信息与按文件字节计算的 MD5，用于回填收藏条目。
#[derive(Debug, Clone)]
pub(super) struct DownloadedBeatmap {
    pub(super) beatmapset_id: Option<i32>,
    pub(super) checksum: String,
    pub(super) ruleset: Option<String>,
    pub(super) difficulty_name: String,
    pub(super) title: String,
    pub(super) artist: String,
    pub(super) creator: String,
}

/// Tauri 命令：计算所选收藏夹的缺失谱面清单。
/// 依次执行本地存在性核对（绑定扫描时间的缓存）与旧 MD5 的 osu! API 反查（需登录）。
#[tauri::command]
/// 供前端调用的 Tauri 命令：读取当前状态或详情。
/// 前端输入在命令层反序列化；失败统一通过 `CommandResult` 返回可展示的原因。
pub async fn get_collection_download_items(
    folder_ids: Vec<String>,
    rulesets: Option<Vec<Ruleset>>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<Vec<CollectionDownloadItem>> {
    let report = |phase: &str, processed, total, message| {
        emit_collection_progress(&app, phase, processed, total, message)
    };
    collection_download_items(
        folder_ids,
        rulesets.as_deref(),
        &state,
        &state.collection_task_cancel,
        &report,
    )
    .await
}

pub(crate) async fn collection_download_items(
    folder_ids: Vec<String>,
    rulesets: Option<&[Ruleset]>,
    state: &AppState,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str, usize, usize, String) + Sync),
) -> CommandResult<Vec<CollectionDownloadItem>> {
    check_collection_cancel(cancel)?;
    let selected = folder_ids.into_iter().collect::<HashSet<_>>();
    let resolution_candidates = {
        let file = state
            .collections
            .value
            .lock()
            .map_err(|_| CommandError::new("COLLECTION_STATE_ERROR", "收藏夹状态不可用"))?;
        file.folders
            .iter()
            .filter(|folder| selected.contains(&folder.id))
            .flat_map(|folder| {
                folder.entries.iter().filter_map(|entry| {
                    entry.checksum.clone().map(|checksum| {
                        (
                            folder.id.clone(),
                            entry.id.clone(),
                            checksum.to_ascii_lowercase(),
                            entry.resolved,
                        )
                    })
                })
            })
            .collect::<Vec<_>>()
    };
    let stable_scan_at = state
        .local_analysis
        .summary(LocalClient::Stable)?
        .map(|summary| summary.scanned_at);
    let presence_cache = state
        .collections
        .value
        .lock()
        .map_err(|_| CommandError::new("COLLECTION_STATE_ERROR", "收藏夹状态不可用"))?
        .local_presence_cache
        .clone();
    // 缓存仅当记录的扫描时间与最近一次 stable 扫描一致时命中，否则重新核对。
    let cached_resolution = resolution_candidates
        .iter()
        .filter_map(|(_, _, checksum, _)| {
            cached_local_presence(&presence_cache, checksum, &stable_scan_at)
                .map(|present| (checksum.clone(), present))
        })
        .collect::<HashMap<_, _>>();
    let checksums_to_scan = resolution_candidates
        .iter()
        .map(|(_, _, checksum, _)| checksum.clone())
        .filter(|checksum| !cached_resolution.contains_key(checksum))
        .collect::<BTreeSet<_>>();
    let mut scanned_resolution = HashMap::new();
    if stable_scan_at.is_some() && !checksums_to_scan.is_empty() {
        report(
            "checking",
            cached_resolution.len(),
            cached_resolution.len() + checksums_to_scan.len(),
            format!(
                "已命中 {} 条缓存，正在核对 {} 个本地谱面 MD5",
                cached_resolution.len(),
                checksums_to_scan.len()
            ),
        );
        check_collection_cancel(cancel)?;
        let found = state
            .local_analysis
            .find_beatmaps_by_md5(LocalClient::Stable, &checksums_to_scan)
            .unwrap_or_default();
        scanned_resolution.extend(
            checksums_to_scan
                .iter()
                .map(|checksum| (checksum.clone(), found.contains_key(checksum))),
        );
    } else if !cached_resolution.is_empty() {
        report(
            "checking",
            cached_resolution.len(),
            cached_resolution.len(),
            format!("已从缓存确认 {} 个谱面 MD5", cached_resolution.len()),
        );
    }
    if !cached_resolution.is_empty() || !scanned_resolution.is_empty() {
        state.collections.update(|file| {
            for (checksum, present) in &scanned_resolution {
                file.local_presence_cache.insert(
                    checksum.clone(),
                    LocalPresenceCacheEntry {
                        present: *present,
                        scan_at: stable_scan_at.clone(),
                    },
                );
            }
            for folder in &mut file.folders {
                if !selected.contains(&folder.id) {
                    continue;
                }
                for entry in &mut folder.entries {
                    let Some(checksum) = entry.checksum.as_deref() else {
                        continue;
                    };
                    if let Some(resolved) = cached_resolution
                        .get(checksum)
                        .or_else(|| scanned_resolution.get(checksum))
                    {
                        entry.resolved = *resolved;
                    }
                }
            }
            Ok(())
        })?;
    }

    missing_collection_download_items(&selected, rulesets, state, cancel, report, |entry| {
        entry.resolved
    })
    .await
}

/// Completes map IDs and builds download items using the destination's presence check.
pub(super) async fn missing_collection_download_items(
    selected: &HashSet<String>,
    rulesets: Option<&[Ruleset]>,
    state: &AppState,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str, usize, usize, String) + Sync),
    is_present: impl Fn(&CollectionEntry) -> bool + Sync,
) -> CommandResult<Vec<CollectionDownloadItem>> {
    check_collection_cancel(cancel)?;
    let unresolved_checksums = {
        let file = state
            .collections
            .value
            .lock()
            .map_err(|_| CommandError::new("COLLECTION_STATE_ERROR", "收藏夹状态不可用"))?;
        file.folders
            .iter()
            .filter(|folder| selected.contains(&folder.id))
            .flat_map(|folder| folder.entries.iter())
            .filter(|entry| {
                !is_present(entry)
                    && entry.beatmapset_id.is_none()
                    && entry_matches_rulesets(entry.ruleset.as_deref(), rulesets)
            })
            .filter_map(|entry| entry.checksum.as_deref().map(str::to_ascii_lowercase))
            .collect::<HashSet<_>>()
    };

    let mut unresolvable_lookup_count = 0usize;
    if !unresolved_checksums.is_empty() {
        report(
            "checking",
            0,
            unresolved_checksums.len(),
            format!("正在查询 {} 个旧 MD5", unresolved_checksums.len()),
        );
        let access_token = ensure_access_token(state).await.map_err(|_| {
            CommandError::new(
                "COLLECTION_LOOKUP_AUTH_REQUIRED",
                format!(
                    "有 {} 个缺失谱面只有旧 MD5。请先登录 osu! 账号，以便查询对应谱面后自动下载",
                    unresolved_checksums.len()
                ),
            )
        })?;
        let mut resolved = HashMap::<String, serde_json::Value>::new();
        // 4 路并发反查；每项处理前检查任务开关，用户取消后立即中止。
        let lookups = stream::iter(unresolved_checksums.iter().cloned())
            .map(|checksum| {
                let access_token = &access_token;
                async move {
                    check_collection_cancel(cancel)?;
                    let value = state
                        .api
                        .lookup_beatmap_by_checksum(access_token, &checksum)
                        .await
                        .ok()
                        .filter(|value| {
                            value
                                .get("id")
                                .and_then(serde_json::Value::as_i64)
                                .is_some()
                                && value
                                    .get("beatmapset_id")
                                    .and_then(serde_json::Value::as_i64)
                                    .is_some()
                        });
                    Ok::<_, CommandError>((checksum, value))
                }
            })
            .buffer_unordered(4);
        futures_util::pin_mut!(lookups);
        let mut processed = 0usize;
        while let Some(result) = lookups.next().await {
            let (checksum, value) = result?;
            if let Some(value) = value {
                resolved.insert(checksum, value);
            }
            processed += 1;
            report(
                "checking",
                processed,
                unresolved_checksums.len(),
                format!(
                    "正在解析旧收藏条目 {}/{}",
                    processed,
                    unresolved_checksums.len()
                ),
            );
        }
        unresolvable_lookup_count = unresolved_checksums.len().saturating_sub(resolved.len());
        if !resolved.is_empty() {
            state.collections.update(|file| {
                for folder in file
                    .folders
                    .iter_mut()
                    .filter(|folder| selected.contains(&folder.id))
                {
                    for entry in &mut folder.entries {
                        let Some(value) = entry
                            .checksum
                            .as_deref()
                            .and_then(|checksum| resolved.get(&checksum.to_ascii_lowercase()))
                        else {
                            continue;
                        };
                        entry.beatmap_id = value
                            .get("id")
                            .and_then(serde_json::Value::as_i64)
                            .and_then(|id| i32::try_from(id).ok());
                        entry.beatmapset_id = value
                            .get("beatmapset_id")
                            .and_then(serde_json::Value::as_i64)
                            .and_then(|id| i32::try_from(id).ok());
                        if let Some(version) =
                            value.get("version").and_then(serde_json::Value::as_str)
                        {
                            entry.difficulty_name = version.to_string();
                        }
                        if let Some(mode) = value.get("mode").and_then(serde_json::Value::as_str) {
                            entry.ruleset = Some(mode.to_string());
                        }
                        if let Some(set) = value.get("beatmapset") {
                            if let Some(title) = set
                                .get("title_unicode")
                                .or_else(|| set.get("title"))
                                .and_then(serde_json::Value::as_str)
                            {
                                entry.title = title.to_string();
                            }
                            if let Some(artist) = set
                                .get("artist_unicode")
                                .or_else(|| set.get("artist"))
                                .and_then(serde_json::Value::as_str)
                            {
                                entry.artist = artist.to_string();
                            }
                            if let Some(creator) =
                                set.get("creator").and_then(serde_json::Value::as_str)
                            {
                                entry.creator = creator.to_string();
                            }
                        }
                    }
                }
                Ok(())
            })?;
        }
    }

    let file = state
        .collections
        .value
        .lock()
        .map_err(|_| CommandError::new("COLLECTION_STATE_ERROR", "收藏夹状态不可用"))?;
    // 汇总仍未解析但已知 beatmapset 的条目，按谱面集去重得到待下载清单。
    let mut seen = HashSet::new();
    let items = file
        .folders
        .iter()
        .filter(|folder| selected.contains(&folder.id))
        .flat_map(|folder| folder.entries.iter())
        .filter(|entry| {
            !is_present(entry) && entry_matches_rulesets(entry.ruleset.as_deref(), rulesets)
        })
        .filter_map(|entry| {
            entry
                .beatmapset_id
                .filter(|id| seen.insert(*id))
                .map(|beatmapset_id| CollectionDownloadItem {
                    beatmapset_id,
                    artist: entry.artist.clone(),
                    title: entry.title.clone(),
                })
        })
        .collect::<Vec<_>>();
    if items.is_empty() && unresolvable_lookup_count > 0 {
        return Err(CommandError::new(
            "COLLECTION_LOOKUP_FAILED",
            format!(
                "{unresolvable_lookup_count} 个缺失谱面只有旧 MD5，osu! 官网未能找到对应谱面，当前无法自动下载"
            ),
        ));
    }
    Ok(items)
}

/// 提取 .osu 文本 `[Metadata]` 段中指定键的值；键名忽略大小写，容忍 BOM。
fn osu_metadata_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut in_metadata = false;
    for raw_line in text.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.starts_with('[') && line.ends_with(']') {
            in_metadata = line.eq_ignore_ascii_case("[Metadata]");
            continue;
        }
        if !in_metadata {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case(key) {
            return Some(value.trim());
        }
    }
    None
}

/// 解析 .osu 文本：`BeatmapID` 缺失或无法解析即失败；
/// MD5 按文件原始字节计算，与 collection.db 记录的难度校验和一致。
pub(super) fn parse_archive_beatmap(bytes: &[u8]) -> (Option<i32>, DownloadedBeatmap) {
    let text = String::from_utf8_lossy(bytes);
    // 2014 前的老 .osu 元数据没有任何 ID 字段（返回 None），靠标题回填兜底。
    let beatmap_id = osu_metadata_value(&text, "BeatmapID")
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|id| *id > 0);
    let beatmapset_id = osu_metadata_value(&text, "BeatmapSetID")
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|id| *id > 0);
    let mode = text.lines().find_map(|raw_line| {
        let line = raw_line.trim();
        line.strip_prefix("Mode:")
            .and_then(|value| value.trim().parse::<u8>().ok())
    });
    let ruleset = mode.map(|value| match value {
        1 => "taiko",
        2 => "fruits",
        3 => "mania",
        _ => "osu",
    });
    (
        beatmap_id,
        DownloadedBeatmap {
            beatmapset_id,
            checksum: format!("{:x}", Md5::digest(bytes)),
            ruleset: ruleset.map(str::to_string),
            difficulty_name: osu_metadata_value(&text, "Version")
                .unwrap_or("")
                .to_string(),
            title: osu_metadata_value(&text, "TitleUnicode")
                .filter(|value| !value.is_empty())
                .or_else(|| osu_metadata_value(&text, "Title"))
                .unwrap_or("")
                .to_string(),
            artist: osu_metadata_value(&text, "ArtistUnicode")
                .filter(|value| !value.is_empty())
                .or_else(|| osu_metadata_value(&text, "Artist"))
                .unwrap_or("")
                .to_string(),
            creator: osu_metadata_value(&text, "Creator")
                .unwrap_or("")
                .to_string(),
        },
    )
}

pub(crate) fn install_job_downloads(
    folder_ids: Vec<String>,
    archive_paths: Vec<String>,
    delete_archives: bool,
    rebuild_osu_db: bool,
    state: &AppState,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str, usize, usize, String) + Sync),
) -> CommandResult<CollectionInstallResult> {
    let mut result = CollectionInstallResult {
        installed_sets: 0,
        extracted_sets: 0,
        resolved_entries: 0,
        unresolved_entries: 0,
    };
    let mut group = Vec::new();
    let mut expanded = 0u128;
    let mut install = |paths| {
        let installed = install_downloads(
            folder_ids.clone(),
            paths,
            delete_archives,
            rebuild_osu_db,
            state,
            cancel,
            report,
        )?;
        result.installed_sets += installed.installed_sets;
        result.extracted_sets += installed.extracted_sets;
        result.resolved_entries += installed.resolved_entries;
        result.unresolved_entries = installed.unresolved_entries;
        Ok::<_, CommandError>(())
    };
    for path in archive_paths {
        check_collection_cancel(cancel)?;
        // 声明值只用于估算分组（.osu 预读和解压各一次）。每组另按实际读取限额。
        let mut archive = zip::ZipArchive::new(BufReader::new(fs::File::open(&path)?))
            .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
        let mut bytes = archive.decompressed_size().unwrap_or(u128::MAX);
        for index in 0..archive.len().min(MAX_ARCHIVE_FILES) {
            let file = archive
                .by_index_raw(index)
                .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
            if file.name().to_ascii_lowercase().ends_with(".osu") {
                bytes = bytes.saturating_add(u128::from(file.size()));
            }
        }
        if !group.is_empty()
            && expanded.saturating_add(bytes) > u128::from(MAX_INSTALL_EXPANDED_BYTES)
        {
            install(std::mem::take(&mut group))?;
            expanded = 0;
        }
        expanded = expanded.saturating_add(bytes);
        group.push(path);
    }
    if !group.is_empty() {
        install(group)?;
    }
    Ok(result)
}

/// Tauri 命令：读取已下载曲包、解压进 stable 的 Songs 目录并回填精确 MD5。
/// 曲包由 OPP 直接解压（不依赖 osu! 启动时序）；解压进 Songs 在 osu! 运行时
/// 也是安全的（游戏 F5/重启时自动发现新谱面），collection.db 写回在其后统一
/// 进行且自行校验游戏状态，因此这里不再拒绝游戏运行中的调用。
/// 自动清理仅适用于从 Stable 专用缓存成功解压的曲包。
#[tauri::command(async)]
pub fn install_collection_downloads(
    folder_ids: Vec<String>,
    archive_paths: Vec<String>,
    delete_archives: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<CollectionInstallResult> {
    let report = |phase: &str, processed, total, message| {
        emit_collection_progress(&app, phase, processed, total, message)
    };
    install_downloads(
        folder_ids,
        archive_paths,
        delete_archives.unwrap_or(false),
        false,
        &state,
        &state.collection_task_cancel,
        &report,
    )
}

pub(crate) fn install_downloads(
    folder_ids: Vec<String>,
    archive_paths: Vec<String>,
    delete_archives: bool,
    rebuild_osu_db: bool,
    state: &AppState,
    cancel: &AtomicBool,
    report: &(dyn Fn(&str, usize, usize, String) + Sync),
) -> CommandResult<CollectionInstallResult> {
    check_collection_cancel(cancel)?;
    let resolved = state.local_analysis.resolved_source(LocalClient::Stable)?;
    let Some(stable_root) = resolved
        .status
        .install_root
        .filter(|_| resolved.status.valid)
        .map(PathBuf::from)
    else {
        return Err(CommandError::new(
            "COLLECTION_SOURCE_UNAVAILABLE",
            "未配置有效的 osu!stable 目录",
        ));
    };
    let managed_cache = stable_root.join(".opp-stable-cache");

    let mut installed_sets = 0usize;
    let mut extracted_sets = 0usize;
    let mut downloaded = HashMap::<i32, DownloadedBeatmap>::new();
    // 老格式（无 ID）.osu 收集于此，靠标题/难度名回填条目。
    let mut legacy_maps: Vec<DownloadedBeatmap> = Vec::new();
    let archive_total = archive_paths.len();
    if archive_total > MAX_INSTALL_ARCHIVES {
        return Err(CommandError::new(
            "COLLECTION_ARCHIVE_LIMIT",
            "单次最多处理 500 个曲包",
        ));
    }
    // 曲包解压目标：优先采用 osu!.cfg 解析出的真实 BeatmapDirectory，未配置时回退 <root>/Songs。
    let songs_root = resolved
        .beatmap_root
        .unwrap_or_else(|| stable_root.join("Songs"));
    fs::create_dir_all(&songs_root)?;
    let mut remaining = MAX_INSTALL_EXPANDED_BYTES;
    report(
        "installing",
        0,
        archive_total,
        format!("正在解压 {archive_total} 个曲包进 Songs 并计算 MD5"),
    );
    // 每个曲包（及包内文件）处理前都检查任务开关，保证可随时取消。
    for value in archive_paths {
        check_collection_cancel(cancel)?;
        let archive_path = PathBuf::from(value);
        if !archive_path.is_file()
            || !archive_path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("osz"))
        {
            continue;
        }
        let compressed_size = fs::metadata(&archive_path)?.len();
        if compressed_size > MAX_ARCHIVE_COMPRESSED_BYTES {
            return Err(CommandError::new(
                "COLLECTION_ARCHIVE_TOO_LARGE",
                "单个曲包压缩体积不得超过 512 MB",
            ));
        }
        let archive_file = fs::File::open(&archive_path)?;
        let mut archive = zip::ZipArchive::new(BufReader::new(archive_file))
            .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
        if archive.len() > MAX_ARCHIVE_FILES {
            return Err(CommandError::new(
                "INVALID_ARCHIVE",
                "曲包内文件数量超出限制",
            ));
        }
        let archive_maps = read_archive_maps(&mut archive, cancel, &mut remaining)?;
        if extract_into_songs(
            &songs_root,
            &archive_path,
            &mut archive,
            &archive_maps,
            cancel,
            &mut remaining,
        )? {
            if rebuild_osu_db && extracted_sets == 0 {
                state.collections.update(|file| {
                    file.pending_stable_rebuilds.insert(stable_root.clone());
                    Ok(())
                })?;
            }
            extracted_sets += 1;
            drop(archive);
            if delete_archives {
                cleanup_extracted_archive(&archive_path, &managed_cache);
            }
        }
        for (beatmap_id, map) in archive_maps {
            match beatmap_id {
                Some(beatmap_id) => {
                    downloaded.insert(beatmap_id, map);
                }
                None => legacy_maps.push(map),
            }
        }
        installed_sets += 1;
        report(
            "installing",
            installed_sets,
            archive_total,
            format!("已解压 {installed_sets}/{archive_total} 个曲包"),
        );
    }

    let selected = folder_ids.into_iter().collect::<HashSet<_>>();
    let cache_scan_at = state
        .local_analysis
        .summary(LocalClient::Stable)?
        .map(|summary| summary.scanned_at);
    check_collection_cancel(cancel)?;
    // 以曲包内 .osu 的精确 MD5 回填未解析条目，并预写存在性缓存避免重复扫描。
    state.collections.update(|file| {
        let (resolved_entries, unresolved_entries) =
            apply_downloaded_maps(file, &selected, &downloaded, &legacy_maps, true);
        for map in downloaded.values().chain(legacy_maps.iter()) {
            file.local_presence_cache.insert(
                map.checksum.clone(),
                LocalPresenceCacheEntry {
                    present: true,
                    scan_at: cache_scan_at.clone(),
                },
            );
        }
        Ok(CollectionInstallResult {
            installed_sets,
            extracted_sets,
            resolved_entries,
            unresolved_entries,
        })
    })
}

/// 只清理专用缓存中的常规文件。保留缓存目录供后续下载批次与重试使用。
pub(super) fn cleanup_extracted_archive(archive_path: &Path, managed_cache: &Path) -> bool {
    let Some(cache_parent) = managed_cache
        .parent()
        .and_then(|path| path.canonicalize().ok())
    else {
        return false;
    };
    let Some(cache_name) = managed_cache.file_name() else {
        return false;
    };
    let in_cache = archive_path
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .is_some_and(|parent| parent == cache_parent.join(cache_name));
    if !in_cache
        || !archive_path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("osz"))
        || !archive_path
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file())
    {
        return false;
    }
    fs::remove_file(archive_path).is_ok()
}

#[derive(Default)]
pub(super) struct ExtractedArchiveBatch {
    pub(super) downloaded: HashMap<i32, DownloadedBeatmap>,
    pub(super) legacy_maps: Vec<DownloadedBeatmap>,
    pub(super) extracted_sets: usize,
    pub(super) extracted_checksums: BTreeSet<String>,
    pub(super) failures: Vec<String>,
}

impl ExtractedArchiveBatch {
    pub(super) fn append(&mut self, batch: Self) {
        self.downloaded.extend(batch.downloaded);
        self.legacy_maps.extend(batch.legacy_maps);
        self.extracted_sets += batch.extracted_sets;
        self.extracted_checksums.extend(batch.extracted_checksums);
        self.failures.extend(batch.failures);
    }
}

/// Validate each archive independently, then materialize it in its own Songs directory.
pub(super) fn extract_archives_for_bundle(
    songs_root: &Path,
    archive_paths: &[String],
) -> CommandResult<ExtractedArchiveBatch> {
    fs::create_dir_all(songs_root)?;
    let mut batch = ExtractedArchiveBatch::default();
    for path in archive_paths {
        let maps = match extract_bundle_archive(songs_root, Path::new(path)) {
            Ok(maps) => maps,
            Err(error) => {
                batch.failures.push(format!("{path}：{}", error.message));
                continue;
            }
        };
        batch.extracted_sets += 1;
        for (beatmap_id, map) in maps {
            batch.extracted_checksums.insert(map.checksum.clone());
            match beatmap_id {
                Some(id) => {
                    batch.downloaded.insert(id, map);
                }
                None => batch.legacy_maps.push(map),
            }
        }
    }
    Ok(batch)
}

fn extract_bundle_archive(
    songs_root: &Path,
    path: &Path,
) -> CommandResult<Vec<(Option<i32>, DownloadedBeatmap)>> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("osz"))
        || fs::metadata(path)?.len() > MAX_ARCHIVE_COMPRESSED_BYTES
    {
        return Err(CommandError::new(
            "INVALID_ARCHIVE",
            "曲包格式或压缩体积不符合要求",
        ));
    }
    let mut archive = zip::ZipArchive::new(BufReader::new(fs::File::open(path)?))
        .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
    if archive.len() > MAX_ARCHIVE_FILES
        || archive
            .decompressed_size()
            .is_none_or(|size| size > u128::from(MAX_INSTALL_EXPANDED_BYTES))
    {
        return Err(CommandError::new(
            "INVALID_ARCHIVE",
            "曲包的文件数或展开体积超出限制",
        ));
    }
    let destination = tempfile::Builder::new()
        .prefix("opp-set-")
        .tempdir_in(songs_root)?;
    let mut maps = Vec::new();
    let mut expanded = 0u64;
    for index in 0..archive.len() {
        let mut file = archive
            .by_index(index)
            .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
        if is_suspicious_compression_ratio(file.size(), file.compressed_size()) {
            return Err(CommandError::new(
                "INVALID_ARCHIVE",
                "曲包包含压缩比异常的文件",
            ));
        }
        let relative = file
            .enclosed_name()
            .ok_or_else(|| CommandError::new("INVALID_ARCHIVE", "曲包包含无效的文件路径"))?;
        if !relative.components().all(|component| {
            matches!(component, std::path::Component::Normal(name) if !name.to_string_lossy().contains([':', '\\']))
        }) {
            return Err(CommandError::new("INVALID_ARCHIVE", "曲包包含无效的文件路径"));
        }
        let target = destination.path().join(relative);
        if file.is_dir() {
            fs::create_dir_all(target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let is_map = target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("osu"));
        let remaining = MAX_INSTALL_EXPANDED_BYTES - expanded;
        let max_bytes = if is_map {
            remaining.min(MAX_OSU_FILE_BYTES)
        } else {
            remaining
        };
        if file.size() > max_bytes {
            return Err(CommandError::new("INVALID_ARCHIVE", "曲包展开体积超出限制"));
        }
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        let written = std::io::copy(&mut file.by_ref().take(max_bytes + 1), &mut output)?;
        if written > max_bytes || written != file.size() {
            return Err(CommandError::new(
                "INVALID_ARCHIVE",
                "曲包文件体积与记录不符",
            ));
        }
        expanded += written;
        if is_map {
            drop(output);
            maps.push(parse_archive_beatmap(&fs::read(target)?));
        }
    }
    if maps.is_empty() {
        return Err(CommandError::new(
            "INVALID_ARCHIVE",
            "曲包中没有 .osu 谱面文件",
        ));
    }
    let _ = destination.keep();
    Ok(maps)
}

/// 将已解析曲包中的精确 MD5 与元数据回填到所选收藏夹条目。
///
/// `mark_resolved` 为 `true` 表示曲包已解压进 Stable `Songs/`（标记本地已解析）；
/// 为 `false` 表示仅解压进了 lazer 导出目录（补齐 `checksum` 以便写入 `collection.db`，
/// 但不把 Stable 本地状态误标为已安装）。
pub(super) fn apply_downloaded_maps(
    file: &mut super::service::CollectionFile,
    selected: &HashSet<String>,
    downloaded: &HashMap<i32, DownloadedBeatmap>,
    legacy_maps: &[DownloadedBeatmap],
    mark_resolved: bool,
) -> (usize, usize) {
    // 谱面集级回退索引：每个集合取最小 BeatmapID 的难度作为代表，
    // 供没有难度 ID 的占位条目（备份恢复、曲包未解析集合）回填。
    let mut downloaded_by_set = HashMap::<i32, (i32, DownloadedBeatmap)>::new();
    for (&beatmap_id, map) in downloaded {
        let Some(set_id) = map.beatmapset_id else {
            continue;
        };
        match downloaded_by_set.get_mut(&set_id) {
            Some(current) if current.0 <= beatmap_id => {}
            current_slot => {
                let value = (beatmap_id, map.clone());
                match current_slot {
                    Some(current) => *current = value,
                    None => {
                        downloaded_by_set.insert(set_id, value);
                    }
                }
            }
        }
    }
    // 老格式（无 ID）.osu 的标题回退索引：先按（标题, 难度名）精确命中，
    // 再退回同标题首个难度，供经典老图的条目回填 MD5。
    let mut legacy_by_difficulty = HashMap::<(String, String), &DownloadedBeatmap>::new();
    let mut legacy_by_title = HashMap::<String, &DownloadedBeatmap>::new();
    for map in legacy_maps {
        let title = map.title.to_lowercase();
        legacy_by_title.entry(title.clone()).or_insert(map);
        if !map.difficulty_name.is_empty() {
            legacy_by_difficulty
                .entry((title, map.difficulty_name.to_lowercase()))
                .or_insert(map);
        }
    }

    let mut resolved_entries = 0usize;
    let mut unresolved_entries = 0usize;
    for folder in &mut file.folders {
        if !selected.contains(&folder.id) {
            continue;
        }
        let mut changed = false;
        for entry in &mut folder.entries {
            if mark_resolved && entry.resolved {
                continue;
            }
            if !mark_resolved
                && entry
                    .checksum
                    .as_deref()
                    .is_some_and(|checksum| !checksum.is_empty())
            {
                continue;
            }
            // 优先按难度 ID 精确命中；占位条目没有难度 ID，退回按
            // 谱面集代表难度回填；老格式曲包再按（标题, 难度名）/标题命中。
            let representative = entry
                .beatmap_id
                .and_then(|id| downloaded.get(&id).map(|map| (Some(id), map)))
                .or_else(|| {
                    entry.beatmapset_id.and_then(|id| {
                        downloaded_by_set
                            .get(&id)
                            .map(|(map_id, map)| (Some(*map_id), map))
                    })
                })
                .or_else(|| {
                    let title = entry.title.to_lowercase();
                    if title.is_empty() {
                        return None;
                    }
                    let by_difficulty = (!entry.difficulty_name.is_empty())
                        .then(|| {
                            legacy_by_difficulty
                                .get(&(title.clone(), entry.difficulty_name.to_lowercase()))
                                .copied()
                        })
                        .flatten();
                    let map = by_difficulty.or_else(|| legacy_by_title.get(&title).copied())?;
                    Some((entry.beatmap_id, map))
                });
            let Some((beatmap_id, map)) = representative else {
                unresolved_entries += 1;
                continue;
            };
            if beatmap_id.is_some() {
                entry.beatmap_id = beatmap_id;
            }
            entry.beatmapset_id = map.beatmapset_id.or(entry.beatmapset_id);
            entry.checksum = Some(map.checksum.clone());
            entry.ruleset = map.ruleset.clone().or(entry.ruleset.clone());
            entry.difficulty_name = map.difficulty_name.clone();
            entry.title = map.title.clone();
            entry.artist = map.artist.clone();
            entry.creator = map.creator.clone();
            if mark_resolved {
                entry.resolved = true;
            }
            resolved_entries += 1;
            changed = true;
        }
        if changed {
            touch(folder);
        }
    }
    (resolved_entries, unresolved_entries)
}

/// 预读与解压共用批次余额。即使 CRC 校验、写入或后续发布失败，已读字节也不退还。
fn copy_archive_entry(
    file: &mut zip::read::ZipFile<'_, BufReader<fs::File>>,
    output: &mut impl std::io::Write,
    remaining: &mut u64,
) -> CommandResult<()> {
    let expected = file.size();
    if expected > *remaining {
        return Err(CommandError::new("INVALID_ARCHIVE", "累计展开体积超出限制"));
    }
    let mut input = file.by_ref().take(expected);
    let result = std::io::copy(&mut input, output);
    *remaining -= expected - input.limit();
    let copied = result?;
    // 验证流已结束并触发 CRC 校验。谎报大小时至多探测一个额外字节，绝不写入。
    let extra = file.read(&mut [0])?;
    *remaining = remaining.saturating_sub(extra as u64);
    if copied != expected || extra != 0 {
        return Err(CommandError::new(
            "INVALID_ARCHIVE",
            format!("曲包文件体积与记录不符：{}", file.name()),
        ));
    }
    Ok(())
}

fn read_archive_maps(
    archive: &mut zip::ZipArchive<BufReader<fs::File>>,
    cancel: &AtomicBool,
    remaining: &mut u64,
) -> CommandResult<Vec<(Option<i32>, DownloadedBeatmap)>> {
    let mut maps = Vec::new();
    for index in 0..archive.len() {
        check_collection_cancel(cancel)?;
        let mut file = archive
            .by_index(index)
            .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
        if is_suspicious_compression_ratio(file.size(), file.compressed_size()) {
            return Err(CommandError::new(
                "INVALID_ARCHIVE",
                format!("曲包包含压缩比异常的文件：{}", file.name()),
            ));
        }
        if !file.name().to_ascii_lowercase().ends_with(".osu") {
            continue;
        }
        if file.size() > MAX_OSU_FILE_BYTES {
            return Err(CommandError::new(
                "INVALID_ARCHIVE",
                "单个 .osu 文件不得超过 16 MB",
            ));
        }
        let mut bytes = Vec::new();
        copy_archive_entry(&mut file, &mut bytes, remaining)?;
        maps.push(parse_archive_beatmap(&bytes));
    }
    Ok(maps)
}

/// 把单个 .osz 曲包解压进 Songs 目录；已安装同前缀目录或无 ID 时返回 false。
fn extract_into_songs(
    songs_root: &Path,
    archive_path: &Path,
    archive: &mut zip::ZipArchive<BufReader<fs::File>>,
    maps: &[(Option<i32>, DownloadedBeatmap)],
    cancel: &AtomicBool,
    remaining: &mut u64,
) -> CommandResult<bool> {
    // 谱面集 ID 优先取包内解析结果，老格式回退到文件名前缀（下载命名保证以 ID 开头）。
    let set_id = maps
        .iter()
        .find_map(|(_, map)| map.beatmapset_id)
        .or_else(|| {
            archive_path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.split_whitespace().next())
                .and_then(|first| first.parse::<i32>().ok())
                .filter(|id| *id > 0)
        });
    let Some(set_id) = set_id else {
        return Ok(false);
    };
    // 已安装检测：Songs 内存在同 ID 前缀目录即视为已安装（含上次解压或游戏自行导入）。
    let prefix = format!("{set_id} ");
    let already_installed = fs::read_dir(songs_root)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name == set_id.to_string() || name.starts_with(&prefix)
        });
    if already_installed {
        return Ok(false);
    }
    let representative = maps.first().map(|(_, map)| map);
    let folder_name = match representative {
        Some(map) if !map.title.is_empty() => {
            format!("{set_id} {} - {}", map.artist.trim(), map.title.trim())
        }
        _ => set_id.to_string(),
    };
    let destination = songs_root.join(sanitize_path_component(&folder_name));
    // Publish the folder only after extraction succeeds so a retry never skips a partial set.
    let staging = songs_root.join(format!(".opp-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&staging)?;
    let extracted = (|| {
        for index in 0..archive.len() {
            check_collection_cancel(cancel)?;
            let mut file = archive
                .by_index(index)
                .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
            if is_suspicious_compression_ratio(file.size(), file.compressed_size()) {
                return Err(CommandError::new(
                    "INVALID_ARCHIVE",
                    format!("曲包包含压缩比异常的文件：{}", file.name()),
                ));
            }
            let Some(relative) = file.enclosed_name() else {
                continue;
            };
            let target = staging.join(sanitize_relative_path(&relative));
            if file.is_dir() {
                fs::create_dir_all(target)?;
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = fs::File::create(&target)?;
            copy_archive_entry(&mut file, &mut output, remaining)?;
        }
        check_collection_cancel(cancel)?;
        fs::rename(&staging, &destination)?;
        Ok::<_, CommandError>(())
    })();
    match extracted {
        Ok(()) => Ok(true),
        Err(error) => {
            let _ = fs::remove_dir_all(staging);
            Err(error)
        }
    }
}

/// 独立的 stable 导入入口（供下载完成后的自动导入与“导入游戏”按钮复用）：
/// 逐个校验 .osz、解析包内 .osu 后解压进 Songs。返回（成功处理数, 失败描述），
/// 成功数包含“已安装而跳过”的曲包；stable 未配置/目录无效返回 Err。
pub(crate) fn import_archives_into_stable_songs(
    state: &AppState,
    archive_paths: &[String],
) -> CommandResult<(usize, Vec<String>)> {
    import_archives_with_cancel(state, archive_paths, &AtomicBool::new(false))
}

pub(crate) fn import_archives_with_cancel(
    state: &AppState,
    archive_paths: &[String],
    cancel: &AtomicBool,
) -> CommandResult<(usize, Vec<String>)> {
    import_archives_with_budget(state, archive_paths, cancel, MAX_INSTALL_EXPANDED_BYTES)
}

/// 按“实际解压字节”的批量累计预算导入：包括预读和失败包已读字节，
/// 超限后干净停止（已解压内容保留，重新导入时 `extract_into_songs` 的
/// 已安装检测会跳过既有谱面集、从剩余部分继续），不回滚不破坏有效内容。
/// 预算参数可注入，测试用小预算验证停止行为。
pub(crate) fn import_archives_with_budget(
    state: &AppState,
    archive_paths: &[String],
    cancel: &AtomicBool,
    max_batch_bytes: u64,
) -> CommandResult<(usize, Vec<String>)> {
    if archive_paths.len() > MAX_INSTALL_ARCHIVES {
        return Err(CommandError::new(
            "COLLECTION_ARCHIVE_LIMIT",
            "单次最多处理 500 个曲包",
        ));
    }
    let resolved = state.local_analysis.resolved_source(LocalClient::Stable)?;
    let Some(root) = resolved
        .status
        .install_root
        .filter(|_| resolved.status.valid)
    else {
        return Err(CommandError::new(
            "COLLECTION_SOURCE_UNAVAILABLE",
            "未配置有效的 osu!stable 目录",
        ));
    };
    let songs_root = resolved
        .beatmap_root
        .unwrap_or_else(|| PathBuf::from(root).join("Songs"));
    fs::create_dir_all(&songs_root)?;
    let mut handled = 0usize;
    let mut failures = Vec::new();
    let mut remaining = max_batch_bytes;
    for value in archive_paths {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if remaining == 0 {
            failures.push(
                "已达单次导入累计展开体积上限，剩余曲包未处理；再次导入会跳过已安装谱面并继续处理剩余部分".into(),
            );
            break;
        }
        let path = PathBuf::from(value);
        let valid = path.is_file()
            && path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("osz"));
        if !valid {
            failures.push(format!("曲包文件不存在：{value}"));
            continue;
        }
        let result = (|| -> CommandResult<bool> {
            // 单包压缩体积与其他曲包入口同一上限；超限按单个失败记录，不中断整批。
            if fs::metadata(&path)?.len() > MAX_ARCHIVE_COMPRESSED_BYTES {
                return Err(CommandError::new(
                    "INVALID_ARCHIVE",
                    "单个曲包压缩体积不得超过 512 MB",
                ));
            }
            let archive_file = fs::File::open(&path)?;
            let mut archive = zip::ZipArchive::new(BufReader::new(archive_file))
                .map_err(|error| CommandError::new("INVALID_ARCHIVE", error.to_string()))?;
            if archive.len() > MAX_ARCHIVE_FILES {
                return Err(CommandError::new(
                    "INVALID_ARCHIVE",
                    "曲包内文件数量超出限制",
                ));
            }
            let maps = read_archive_maps(&mut archive, cancel, &mut remaining)?;
            extract_into_songs(
                &songs_root,
                &path,
                &mut archive,
                &maps,
                cancel,
                &mut remaining,
            )
        })();
        match result {
            Ok(_) => handled += 1,
            Err(_) if cancel.load(Ordering::Relaxed) => break,
            Err(error) => failures.push(format!("无法导入 {}：{}", path.display(), error.message)),
        }
    }
    Ok((handled, failures))
}

/// 清洗单个路径组件：替换 Windows 非法字符与控制符，截断长度，防空串。
pub(crate) fn sanitize_path_component(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|character| {
            if character.is_control() || r#"<>:"/\|?*"#.contains(character) {
                '_'
            } else {
                character
            }
        })
        .take(150)
        .collect();
    let sanitized = sanitized.trim_matches([' ', '.']).to_string();
    if sanitized.is_empty() {
        "beatmap".into()
    } else {
        sanitized
    }
}

/// 逐组件清洗相对路径，保留目录层级。
fn sanitize_relative_path(path: &Path) -> PathBuf {
    path.components()
        .filter_map(|component| component.as_os_str().to_str())
        .map(sanitize_path_component)
        .fold(PathBuf::new(), |accumulated, part| accumulated.join(part))
}
