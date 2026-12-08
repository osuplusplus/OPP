//! osu!stable `collection.db` 的二进制读写与收藏夹同步编排。
//! 文件格式：小端 `i32` 版本号、`i32` 收藏夹数量，随后每个收藏夹依次为
//! 名称字符串、`i32` 成员数量、数量个以难度 MD5 为内容的字符串；
//! 字符串采用 osu! 变长编码：空串为 `0x00`，否则 `0x0b` + ULEB128 长度 + UTF-8 字节。
//! 同步以 SHA-256 指纹识别外部修改，写回走“临时文件 + 备份 + 失败回滚”流程。

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

use chrono::Utc;
use md5::Md5;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

use super::{CollectionBackupStatus, CollectionWriteResult, LazerExportResult};
use super::{
    CollectionCandidate, CollectionDeleteResult, CollectionEntry, CollectionFolder,
    CollectionRefreshItem, CollectionRefreshPreview, CollectionSnapshot, CollectionSource,
    CollectionSourceStatus, CollectionSyncStatus, service::CollectionService,
    task::ensure_collection_task_active,
};
use super::{downloads, lazer};
use crate::{
    error::{CommandError, CommandResult},
    features::{
        game_session::get_game_status,
        local_analysis::{LocalBeatmapSummary, LocalClient},
    },
    infrastructure::logging::global as logger_global,
    state::AppState,
};

/// collection.db 中单个收藏夹：名称与成员难度文件的 MD5 校验和列表。
#[derive(Debug, Clone)]
pub(super) struct StableCollection {
    pub(super) name: String,
    pub(super) checksums: Vec<String>,
}

/// 整个 collection.db 的内存镜像；版本号解析时保留，写回未知版本回退 `20200101`。
#[derive(Debug, Clone)]
pub(super) struct StableDb {
    pub(super) version: i32,
    pub(super) folders: Vec<StableCollection>,
}

/// 读取小端 `i32`；字节不足或偏移溢出时返回解析错误而非 panic。
fn read_i32(bytes: &[u8], offset: &mut usize) -> CommandResult<i32> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CommandError::new("COLLECTION_PARSE_FAILED", "收藏夹文件长度无效"))?;
    let slice = bytes
        .get(*offset..end)
        .ok_or_else(|| CommandError::new("COLLECTION_PARSE_FAILED", "收藏夹文件不完整"))?;
    *offset = end;
    Ok(i32::from_le_bytes(slice.try_into().expect("i32 slice")))
}

/// 读取无符号 LEB128 变长整数，stable 用它编码字符串的字节长度。
pub(super) fn read_uleb(bytes: &[u8], offset: &mut usize) -> CommandResult<usize> {
    // Stable 数据库使用无符号 LEB128；每次读取都检查边界和移位长度。
    let mut value = 0usize;
    let mut shift = 0usize;
    loop {
        let byte = *bytes
            .get(*offset)
            .ok_or_else(|| CommandError::new("COLLECTION_PARSE_FAILED", "收藏夹字符串不完整"))?;
        *offset += 1;
        value |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift > 56 {
            return Err(CommandError::new(
                "COLLECTION_PARSE_FAILED",
                "收藏夹字符串长度无效",
            ));
        }
    }
}

/// 读取 osu! 字符串：`0x00` 表示空串；其余必须以 `0x0b` 开头，
/// 后随 ULEB128 字节长度与 UTF-8 内容。
fn read_osu_string(bytes: &[u8], offset: &mut usize) -> CommandResult<String> {
    let marker = *bytes
        .get(*offset)
        .ok_or_else(|| CommandError::new("COLLECTION_PARSE_FAILED", "收藏夹字符串不完整"))?;
    *offset += 1;
    if marker == 0 {
        return Ok(String::new());
    }
    if marker != 0x0b {
        return Err(CommandError::new(
            "COLLECTION_PARSE_FAILED",
            "收藏夹字符串标记无效",
        ));
    }
    let length = read_uleb(bytes, offset)?;
    let end = offset
        .checked_add(length)
        .ok_or_else(|| CommandError::new("COLLECTION_PARSE_FAILED", "收藏夹字符串长度无效"))?;
    let slice = bytes
        .get(*offset..end)
        .ok_or_else(|| CommandError::new("COLLECTION_PARSE_FAILED", "收藏夹字符串不完整"))?;
    *offset = end;
    String::from_utf8(slice.to_vec())
        .map_err(|_| CommandError::new("COLLECTION_PARSE_FAILED", "收藏夹字符串不是 UTF-8"))
}

/// 写入无符号 LEB128 变长整数，`read_uleb` 的逆操作。
pub(super) fn push_uleb(value: usize, output: &mut Vec<u8>) {
    let mut value = value;
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        output.push(byte);
        if value == 0 {
            break;
        }
    }
}

/// 写入 osu! 字符串：空串写单个 `0x00`，否则 `0x0b` + ULEB128 长度 + 字节内容。
fn push_osu_string(value: &str, output: &mut Vec<u8>) {
    if value.is_empty() {
        output.push(0);
        return;
    }
    output.push(0x0b);
    push_uleb(value.len(), output);
    output.extend_from_slice(value.as_bytes());
}

/// 解析 collection.db 二进制；收藏夹与成员数量设上限，防止损坏文件引发巨量分配。
pub(super) fn parse_stable_db(bytes: &[u8]) -> CommandResult<StableDb> {
    // 只解析 collections.db 所需字段，保留未知字段的二进制边界检查以兼容版本变更。
    let mut offset = 0;
    let version = read_i32(bytes, &mut offset)?;
    let count = read_i32(bytes, &mut offset)?;
    if !(0..=10_000).contains(&count) {
        return Err(CommandError::new(
            "COLLECTION_PARSE_FAILED",
            "收藏夹数量超出限制",
        ));
    }
    let mut folders = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let name = read_osu_string(bytes, &mut offset)?;
        let maps = read_i32(bytes, &mut offset)?;
        if !(0..=100_000).contains(&maps) {
            return Err(CommandError::new(
                "COLLECTION_PARSE_FAILED",
                "收藏夹谱面数超出限制",
            ));
        }
        let mut checksums = Vec::with_capacity(maps as usize);
        for _ in 0..maps {
            checksums.push(read_osu_string(bytes, &mut offset)?);
        }
        folders.push(StableCollection { name, checksums });
    }
    Ok(StableDb { version, folders })
}

/// 将内存镜像编码为 collection.db 字节流；集合数量超出 `i32` 范围时拒绝写入。
pub(super) fn encode_stable_db(db: &StableDb) -> CommandResult<Vec<u8>> {
    // 写回时使用与 stable 客户端相同的字段顺序和字符串编码，保证客户端可继续读取。
    let mut output = Vec::new();
    output.extend_from_slice(&db.version.to_le_bytes());
    let count = i32::try_from(db.folders.len())
        .map_err(|_| CommandError::new("COLLECTION_WRITE_FAILED", "收藏夹数量过多"))?;
    output.extend_from_slice(&count.to_le_bytes());
    for folder in &db.folders {
        push_osu_string(&folder.name, &mut output);
        let maps = i32::try_from(folder.checksums.len())
            .map_err(|_| CommandError::new("COLLECTION_WRITE_FAILED", "收藏夹谱面过多"))?;
        output.extend_from_slice(&maps.to_le_bytes());
        for checksum in &folder.checksums {
            push_osu_string(checksum, &mut output);
        }
    }
    Ok(output)
}

/// 定位 osu!stable 安装目录下的 `collection.db`；目录未配置时报来源不可用。
pub(super) fn stable_path(state: &AppState) -> CommandResult<PathBuf> {
    let source = state.local_analysis.source_status(LocalClient::Stable)?;
    let root = source.install_root.ok_or_else(|| {
        CommandError::new("COLLECTION_SOURCE_UNAVAILABLE", "未配置 osu!stable 目录")
    })?;
    Ok(PathBuf::from(root).join("collection.db"))
}

/// 计算文件内容的 SHA-256 指纹，用于识别 OPP 之外的外部修改。
fn file_fingerprint(path: &Path) -> CommandResult<String> {
    let bytes = fs::read(path)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// 汇总 stable 与 lazer 两个来源的可用性：
/// stable 目录有效即可读写 collection.db；lazer 目录有效即可本地读取
/// client.realm，但 Realm 只读、仅提供只读镜像。
pub(super) fn source_statuses(state: &AppState) -> Vec<CollectionSourceStatus> {
    [LocalClient::Stable, LocalClient::Lazer]
        .into_iter()
        .map(|client| {
            let source = state.local_analysis.source_status(client).ok();
            let available = source.as_ref().is_some_and(|value| value.valid);
            let (read_only, message) = match client {
                LocalClient::Stable => (
                    false,
                    if available {
                        "可读取和写回 collection.db"
                    } else {
                        "请先在设置中配置 osu!stable 目录"
                    },
                ),
                LocalClient::Lazer => (
                    true,
                    if available {
                        "可本地读取 lazer 收藏夹（只读）"
                    } else {
                        "请先在设置中配置 osu!lazer 数据目录"
                    },
                ),
            };
            CollectionSourceStatus {
                client,
                available,
                read_only,
                message: message.into(),
                refreshed_at: None,
            }
        })
        .collect()
}

/// Tauri 命令：返回全部收藏夹与各来源可用性组成的快照。
#[tauri::command(async)]
pub async fn list_collections(app: AppHandle) -> CommandResult<CollectionSnapshot> {
    crate::infrastructure::tasks::blocking_io("list_collections", move || {
        let state = app.state::<AppState>();
        state.collections.snapshot(source_statuses(&state))
    })
    .await?
}

/// Tauri 命令：检查与 `collection.db` 的同步状态。
/// 以磁盘文件 SHA-256 与内存指纹对比，区分“OPP 待写回”与“游戏侧外部修改”，
/// 并统计缺失谱面中可自动下载（已知谱面集）与仅有旧 MD5 的数量。
#[tauri::command(async)]
pub async fn get_collection_sync_status(app: AppHandle) -> CommandResult<CollectionSyncStatus> {
    crate::infrastructure::tasks::blocking_io("get_collection_sync_status", move || {
        let state = app.state::<AppState>();
        let path = match stable_path(&state) {
            Ok(path) => path,
            Err(_) => {
                return Ok(CollectionSyncStatus {
                    available: false,
                    in_sync: false,
                    pending_changes: false,
                    game_changed: false,
                    missing_downloadable_count: 0,
                    missing_unresolved_count: 0,
                    sources: vec![],
                });
            }
        };
        let current_fingerprint = if path.is_file() {
            file_fingerprint(&path)?
        } else {
            String::new()
        };
        let file = state
            .collections
            .value
            .lock()
            .map_err(|_| CommandError::new("COLLECTION_STATE_ERROR", "收藏夹状态不可用"))?;
        let pending_changes = file
            .folders
            .iter()
            .any(|folder| folder.participates_in_stable() && folder.pending_write)
            // 待落库的删除同样算作待写回：全局监视器据此在游戏退出后补写。
            || !file.pending_stable_deletions.is_empty();
        let game_changed = file.stable_fingerprint.as_deref().unwrap_or("") != current_fingerprint;
        let mut downloadable_sets = HashSet::new();
        let mut missing_unresolved_count = 0;
        for entry in file
            .folders
            .iter()
            .filter(|folder| folder.participates_in_stable())
            .flat_map(|folder| &folder.entries)
            .filter(|entry| !entry.resolved)
        {
            if let Some(beatmapset_id) = entry.beatmapset_id {
                downloadable_sets.insert(beatmapset_id);
            } else {
                missing_unresolved_count += 1;
            }
        }
        Ok(CollectionSyncStatus {
            available: true,
            in_sync: !pending_changes && !game_changed,
            pending_changes,
            game_changed,
            missing_downloadable_count: downloadable_sets.len(),
            missing_unresolved_count,
            sources: vec![],
        })
    })
    .await?
}

/// 由校验和构造收藏条目，按优先级回退：本地索引命中则填全元数据，
/// 否则沿用旧条目（仅刷新校验和），两者皆无时生成“未解析谱面”占位。
pub(super) fn stable_collection_entry(
    checksum: String,
    local: Option<&LocalBeatmapSummary>,
    previous: Option<&CollectionEntry>,
) -> CollectionEntry {
    if let Some(local) = local {
        return CollectionEntry {
            id: previous
                .map(|entry| entry.id.clone())
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            checksum: Some(checksum.to_ascii_lowercase()),
            beatmap_id: local.beatmap_id,
            beatmapset_id: local.beatmap_set_id,
            ruleset: Some(local.ruleset.to_string()),
            difficulty_name: local.difficulty_name.clone(),
            title: local.title_unicode.clone(),
            artist: local.artist_unicode.clone(),
            creator: local.creator.clone(),
            resolved: true,
        };
    }
    if let Some(previous) = previous {
        let mut preserved = previous.clone();
        preserved.checksum = Some(checksum.to_ascii_lowercase());
        return preserved;
    }
    CollectionEntry {
        id: Uuid::new_v4().to_string(),
        checksum: Some(checksum.to_ascii_lowercase()),
        beatmap_id: None,
        beatmapset_id: None,
        ruleset: None,
        difficulty_name: "未解析难度".into(),
        title: "未解析谱面".into(),
        artist: String::new(),
        creator: String::new(),
        resolved: false,
    }
}

/// 收集条目中非空校验和（统一小写）。collection.db 只保存难度 MD5，
/// OPP 在线添加、尚未下载（无校验和）的条目不参与游戏侧差异比对。
pub(super) fn entry_checksum_set(entries: &[CollectionEntry]) -> BTreeSet<String> {
    entries
        .iter()
        .filter_map(|entry| {
            entry
                .checksum
                .as_deref()
                .filter(|checksum| !checksum.is_empty())
                .map(|checksum| checksum.to_ascii_lowercase())
        })
        .collect()
}

/// 游戏侧缺失的参与同步文件夹是否应随读取一并删除：
/// Stable 来源（本就来自游戏）与已写回过的 OPP 文件夹（`pending_write=false`
/// 意味着它曾被写入 collection.db）视为游戏侧删除，删除随之传播；
/// 从未写回的 OPP 文件夹保留，避免误删刚在 OPP 创建的内容。
fn missing_folder_is_removal(folder: &CollectionFolder) -> bool {
    folder.source == CollectionSource::Stable || !folder.pending_write
}

/// 游戏侧收藏夹名称是否属于 OPP 已删除、尚未写入 collection.db 的名单：
/// 读取与差异预览都跳过这些名字——用户的删除意图优先，合并不得复活它们。
fn is_pending_deletion(file: &super::service::CollectionFile, name: &str) -> bool {
    file.pending_stable_deletions
        .iter()
        .any(|pending| pending == name)
}

/// osu!stable 是否正在运行（运行中写 collection.db 会被游戏退出时的回写覆盖）。
/// 直接读监视循环缓存的快照，与 `get_game_status` 命令同源。
fn stable_game_running(state: &AppState) -> CommandResult<bool> {
    let current = state
        .game_monitor
        .current
        .lock()
        .map_err(|_| CommandError::new("GAME_STATUS_LOCKED", "游戏状态不可用"))?;
    Ok(current
        .clients
        .iter()
        .any(|client| client.client == LocalClient::Stable && client.running))
}

/// 按名称把 collection.db 的收藏夹与参与 stable 同步的内部文件夹逐一配对
/// （重名按出现顺序配对，`claimed` 防止多个内部文件夹指向同一来源）。
/// 返回每个 db 收藏夹匹配到的内部文件夹下标，以及完全未被匹配的参与同步
/// 文件夹下标；预览与应用共用此配对，保证两边分类一致。
fn pair_stable_folders(
    db: &StableDb,
    folders: &[CollectionFolder],
) -> (Vec<Option<usize>>, Vec<usize>) {
    let mut claimed = HashSet::new();
    let mut pairs = Vec::with_capacity(db.folders.len());
    for item in &db.folders {
        let existing = folders
            .iter()
            .enumerate()
            .find(|(index, folder)| {
                folder.participates_in_stable()
                    && folder.name == item.name
                    && !claimed.contains(index)
            })
            .map(|(index, _)| index);
        if let Some(index) = existing {
            claimed.insert(index);
        }
        pairs.push(existing);
    }
    let unmatched = (0..folders.len())
        .filter(|index| folders[*index].participates_in_stable() && !claimed.contains(index))
        .collect();
    (pairs, unmatched)
}

/// 读取磁盘上的 collection.db 并合并进内部副本：
/// 按名称与参与同步的文件夹逐一配对更新，新名称导入；游戏侧未出现的
/// 文件夹按 `missing_folder_is_removal` 决定删除或保留（从未写回的 OPP
/// 文件夹不动）。文件不存在时视为空库（版本 `20200101`）。
fn refresh_stable_collections(
    path: PathBuf,
    collections: std::sync::Arc<CollectionService>,
    local_analysis: std::sync::Arc<crate::features::local_analysis::LocalAnalysisService>,
) -> CommandResult<()> {
    // Refresh the incremental local index first so collection.db hashes are
    // resolved against the files that are currently in the Songs directory.
    // A concurrent scan is harmless: the existing index remains available.
    let _ = local_analysis.scan(LocalClient::Stable, false, std::sync::Arc::new(|_| {}));
    let (db, fingerprint) = if path.is_file() {
        let bytes = fs::read(&path)?;
        (
            parse_stable_db(&bytes)?,
            format!("{:x}", Sha256::digest(&bytes)),
        )
    } else {
        (
            StableDb {
                version: 20200101,
                folders: Vec::new(),
            },
            String::new(),
        )
    };
    let checksums = db
        .folders
        .iter()
        .flat_map(|folder| folder.checksums.iter())
        .map(|checksum| checksum.to_ascii_lowercase())
        .collect::<std::collections::BTreeSet<_>>();
    let resolved = local_analysis
        .find_beatmaps_by_md5(LocalClient::Stable, &checksums)
        .unwrap_or_default();
    collections.update(|file| {
        let now = Utc::now().to_rfc3339();
        // 跳过 OPP 已删除、尚未落库的名字：合并不得复活用户删除的收藏夹。
        let mut db = db;
        db.folders
            .retain(|folder| !is_pending_deletion(file, &folder.name));
        let (pairs, unmatched) = pair_stable_folders(&db, &file.folders);
        let mut retained_ids = HashSet::new();
        let mut imported = Vec::new();
        for (item, existing) in db.folders.into_iter().zip(pairs) {
            let previous_entries = existing
                .map(|index| file.folders[index].entries.clone())
                .unwrap_or_default();
            // OPP 在线添加、尚未下载的条目（无校验和）游戏侧从未见过，
            // 读取时原样保留，避免被 collection.db 的镜像静默清掉。
            let online_only = previous_entries
                .iter()
                .filter(|entry| entry.checksum.as_deref().is_none_or(str::is_empty))
                .cloned()
                .collect::<Vec<_>>();
            let mut entries = item
                .checksums
                .into_iter()
                .map(|checksum| {
                    let local = resolved.get(&checksum.to_ascii_lowercase());
                    let previous = previous_entries.iter().find(|entry| {
                        entry
                            .checksum
                            .as_deref()
                            .is_some_and(|value| value.eq_ignore_ascii_case(&checksum))
                    });
                    stable_collection_entry(checksum, local, previous)
                })
                .collect::<Vec<_>>();
            let keeps_pending_write = !online_only.is_empty();
            entries.extend(online_only);
            if let Some(index) = existing {
                retained_ids.insert(file.folders[index].id.clone());
                let folder = &mut file.folders[index];
                // 保留的在线条目尚未写入 collection.db，文件夹仍处于待写回状态。
                folder.pending_write = keeps_pending_write;
                folder.entries = entries;
                folder.updated_at = now.clone();
            } else {
                imported.push(CollectionFolder {
                    id: Uuid::new_v4().to_string(),
                    name: item.name,
                    creator: "本地游戏收藏夹".into(),
                    created_at: now.clone(),
                    updated_at: now.clone(),
                    source: CollectionSource::Stable,
                    read_only: false,
                    pending_write: false,
                    stable_sync: true,
                    pool: None,
                    entries,
                    external_id: None,
                    external_fingerprint: None,
                    last_read_at: Some(now.clone()),
                    backup_path: None,
                    backup_fingerprint: None,
                    backup_confirmed_at: None,
                });
            }
        }
        // 未在游戏侧出现的参与同步文件夹：Stable 来源与已写回过的 OPP 文件夹
        // 随之删除（游戏侧删除传播到 OPP），从未写回的 OPP 文件夹保留。
        let removed_ids = unmatched
            .iter()
            .filter(|index| missing_folder_is_removal(&file.folders[**index]))
            .filter_map(|index| file.folders.get(*index).map(|folder| folder.id.clone()))
            .collect::<HashSet<_>>();
        file.folders.retain(|folder| {
            !folder.participates_in_stable()
                || retained_ids.contains(&folder.id)
                || !removed_ids.contains(&folder.id)
        });
        file.folders.extend(imported);
        file.stable_version = Some(db.version);
        file.stable_fingerprint = Some(fingerprint);
        file.refreshed_at = Some(now);
        Ok(())
    })
}

/// Tauri 命令：刷新指定客户端的收藏夹并返回最新快照（stable 合并、lazer 全量替换）。
#[tauri::command]
/// 供前端调用的 Tauri 命令：刷新外部状态。
/// 前端输入在命令层反序列化；失败统一通过 `CommandResult` 返回可展示的原因。
pub async fn refresh_collections(
    client: LocalClient,
    app: AppHandle,
) -> CommandResult<CollectionSnapshot> {
    refresh_impl(client, &app.state::<AppState>()).await?;
    list_collections(app).await
}

/// 刷新实现：lazer 在阻塞线程上本地解析 `client.realm` 并全量替换镜像；
/// stable 交给后台线程做 collection.db 解析与合并，避免阻塞调用方。
pub(crate) async fn refresh_impl(client: LocalClient, state: &AppState) -> CommandResult<()> {
    // stable 刷新把游戏侧状态镜像进内部副本：同名文件夹以游戏侧为准
    // （OPP 未写回的在线条目除外），游戏侧已删除的同步文件夹随之移除。
    if client == LocalClient::Lazer {
        return lazer::refresh_lazer_collections(state).await;
    }
    let path = stable_path(state)?;
    let collections = std::sync::Arc::clone(&state.collections);
    let local_analysis = std::sync::Arc::clone(&state.local_analysis);
    crate::infrastructure::tasks::background("refresh_stable_collections", move || {
        refresh_stable_collections(path, collections, local_analysis)
    })
    .await??;
    Ok(())
}

/// 只读计算「读取 Stable」将产生的差异：不做本地索引扫描、不改动内部状态
/// 与 collection.db，仅按名称配对后对比 MD5 集合（无校验和的 OPP 在线条目
/// 不参与比对，视为 OPP 侧私有内容）。
pub(super) fn preview_stable_refresh(
    path: &Path,
    collections: &std::sync::Arc<CollectionService>,
) -> CommandResult<CollectionRefreshPreview> {
    let db = if path.is_file() {
        parse_stable_db(&fs::read(path)?)?
    } else {
        // 与应用路径一致：文件缺失视作空库，全部同步文件夹都会计入删除。
        StableDb {
            version: 20200101,
            folders: Vec::new(),
        }
    };
    let file = collections
        .value
        .lock()
        .map_err(|_| CommandError::new("COLLECTION_STATE_ERROR", "收藏夹状态不可用"))?;
    // 跳过 OPP 已删除、尚未落库的名字：它们不是游戏侧新增，读取后也不会导入。
    let mut db = db;
    db.folders
        .retain(|item| !is_pending_deletion(&file, &item.name));
    let (pairs, unmatched) = pair_stable_folders(&db, &file.folders);
    let mut preview = CollectionRefreshPreview {
        client: LocalClient::Stable,
        has_changes: false,
        additions: Vec::new(),
        updates: Vec::new(),
        removals: Vec::new(),
        preserved: Vec::new(),
    };
    for (item, existing) in db.folders.iter().zip(&pairs) {
        if let Some(index) = existing {
            let folder = &file.folders[*index];
            let game = item
                .checksums
                .iter()
                .map(|checksum| checksum.to_ascii_lowercase())
                .collect::<BTreeSet<_>>();
            let ours = entry_checksum_set(&folder.entries);
            let entries_added = game.difference(&ours).count();
            let entries_removed = ours.difference(&game).count();
            if entries_added > 0 || entries_removed > 0 {
                preview.updates.push(CollectionRefreshItem {
                    name: item.name.clone(),
                    source: folder.source.clone(),
                    entry_count: item.checksums.len(),
                    entries_added,
                    entries_removed,
                    pending_overwrite: folder.pending_write,
                });
            }
        } else {
            preview.additions.push(CollectionRefreshItem {
                name: item.name.clone(),
                source: CollectionSource::Stable,
                entry_count: item.checksums.len(),
                entries_added: 0,
                entries_removed: 0,
                pending_overwrite: false,
            });
        }
    }
    for index in unmatched {
        let folder = &file.folders[index];
        let item = CollectionRefreshItem {
            name: folder.name.clone(),
            source: folder.source.clone(),
            entry_count: folder.entries.len(),
            entries_added: 0,
            entries_removed: 0,
            pending_overwrite: false,
        };
        if missing_folder_is_removal(folder) {
            preview.removals.push(item);
        } else {
            preview.preserved.push(item);
        }
    }
    // 仅有“保留”项（OPP 从未写回的新建收藏夹）不构成游戏侧差异。
    preview.has_changes = !(preview.additions.is_empty()
        && preview.updates.is_empty()
        && preview.removals.is_empty());
    Ok(preview)
}

/// Tauri 命令：预览「读取 Stable / lazer」将产生的差异。只读操作，既不改动
/// OPP 内部状态也不触碰游戏侧文件；前端据此弹窗确认后再执行真正的刷新。
#[tauri::command(async)]
pub async fn preview_collection_refresh(
    client: LocalClient,
    app: AppHandle,
) -> CommandResult<CollectionRefreshPreview> {
    let state = app.state::<AppState>();
    if client == LocalClient::Lazer {
        let realm_path = lazer::lazer_realm_path(&state)?;
        let collections = std::sync::Arc::clone(&state.collections);
        return crate::infrastructure::tasks::blocking_io("preview_lazer_refresh", move || {
            lazer::preview_lazer_refresh(&realm_path, &collections)
        })
        .await?;
    }
    let path = stable_path(&state)?;
    let collections = std::sync::Arc::clone(&state.collections);
    crate::infrastructure::tasks::blocking_io("preview_stable_refresh", move || {
        preview_stable_refresh(&path, &collections)
    })
    .await?
}

/// Tauri 命令：查询备份状态，含目标文件指纹与备份目录（可在设置中指定）内的文件列表。
#[tauri::command(async)]
pub fn get_collection_backup_status(
    client: LocalClient,
    state: State<'_, AppState>,
) -> CommandResult<CollectionBackupStatus> {
    let target = match client {
        LocalClient::Stable => stable_path(&state).ok(),
        // lazer 收藏夹在数据目录的 client.realm（与安装目录不同）。
        LocalClient::Lazer => state
            .local_analysis
            .source_status(LocalClient::Lazer)
            .ok()
            .and_then(|s| s.data_root)
            .map(|r| PathBuf::from(r).join("client.realm")),
    };
    let dir = state
        .store
        .settings_snapshot()?
        .collection_backup_directory
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("collection-backups"));
    let backups = fs::read_dir(&dir)
        .ok()
        .into_iter()
        .flat_map(|it| it.filter_map(Result::ok))
        .filter_map(|e| e.path().to_str().map(str::to_string))
        .collect::<Vec<_>>();
    let fingerprint = target
        .as_ref()
        .filter(|p| p.is_file())
        .and_then(|p| file_fingerprint(p).ok());
    Ok(CollectionBackupStatus {
        client,
        target: target.map(|p| p.display().to_string()),
        fingerprint,
        latest: backups.last().cloned(),
        backups,
    })
}

/// Tauri 命令：复制收藏夹文件生成“客户端-时间戳-指纹前 12 位”命名的备份。
#[tauri::command(async)]
pub fn create_collection_backup(
    client: LocalClient,
    state: State<'_, AppState>,
) -> CommandResult<CollectionBackupStatus> {
    let status = get_collection_backup_status(client, state.clone())?;
    let target =
        status.target.clone().map(PathBuf::from).ok_or_else(|| {
            CommandError::new("COLLECTION_SOURCE_UNAVAILABLE", "收藏夹文件不可用")
        })?;
    if !target.is_file() {
        return Ok(status);
    }
    let dir = PathBuf::from("collection-backups");
    fs::create_dir_all(&dir)?;
    let stamp = Utc::now().format("%Y%m%d-%H%M%S");
    let fp = status.fingerprint.clone().unwrap_or_default();
    let out = dir.join(format!(
        "{}-{}-{}.bak",
        client,
        stamp,
        &fp[..fp.len().min(12)]
    ));
    fs::copy(&target, &out)?;
    get_collection_backup_status(client, state)
}

/// Tauri 命令：用备份文件覆盖当前收藏夹；对应客户端游戏运行中时拒绝执行。
#[tauri::command(async)]
pub fn restore_collection_backup(
    client: LocalClient,
    backup_path: String,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    if get_game_status(state.clone())?
        .clients
        .iter()
        .any(|c| c.client == client && c.running)
    {
        return Err(CommandError::new(
            "GAME_RUNNING",
            "请关闭游戏后再恢复收藏夹",
        ));
    }
    let target = get_collection_backup_status(client, state)?
        .target
        .ok_or_else(|| CommandError::new("COLLECTION_SOURCE_UNAVAILABLE", "收藏夹文件不可用"))?;
    let source = PathBuf::from(backup_path);
    if !source.is_file() {
        return Err(CommandError::new("BACKUP_NOT_FOUND", "备份文件不存在"));
    }
    fs::copy(source, target)?;
    Ok(())
}

/// Tauri 命令：新建 OPP 本地收藏夹，默认参与 stable 同步并立即进入待写回状态。
#[tauri::command(async)]
pub async fn create_collection(
    name: String,
    creator: String,
    app: AppHandle,
) -> CommandResult<CollectionFolder> {
    crate::infrastructure::tasks::blocking_io("create_collection", move || {
        let state = app.state::<AppState>();

        state.collections.create(&name, &creator)
    })
    .await?
}
/// Tauri 命令：重命名收藏夹；只读文件夹会被拒绝。
#[tauri::command(async)]
pub async fn rename_collection(
    folder_id: String,
    name: String,
    app: AppHandle,
) -> CommandResult<()> {
    crate::infrastructure::tasks::blocking_io("rename_collection", move || {
        let state = app.state::<AppState>();

        state.collections.rename(&folder_id, &name)
    })
    .await?
}
/// 删除收藏夹并尽量把删除同步落到 `collection.db`：
/// 不参与 Stable 同步的收藏夹（图池、lazer 镜像等）仅本地删除；参与同步的
/// 文件夹在 osu! 未运行时立即重写 collection.db，指纹冲突（通常是游戏退出时
/// 回写了文件）则先合并游戏侧再重试一次——待落库名单保证已删名字不复活；
/// osu! 运行中则记录待落库名单，由全局监视器在游戏退出后自动补写。
pub(super) fn delete_collection_impl(
    folder_id: &str,
    state: &AppState,
) -> CommandResult<CollectionDeleteResult> {
    let folder = state.collections.folder(folder_id)?;
    // 本地删除同时把参与同步的名字记入待落库名单（见 service::delete）。
    state.collections.delete(folder_id)?;
    if !folder.participates_in_stable() {
        return Ok(CollectionDeleteResult {
            name: folder.name,
            stable_removed: false,
            deferred: false,
            written_folders: 0,
        });
    }
    // 与自动补写一致：删除触发的写回不受历史取消标志影响。
    state.collection_task_cancel.store(false, Ordering::Relaxed);
    if stable_game_running(state)? {
        return Ok(CollectionDeleteResult {
            name: folder.name,
            stable_removed: false,
            deferred: true,
            written_folders: 0,
        });
    }
    let written = match write_stable_db(state) {
        Ok(result) => result,
        Err(error) if error.code == "COLLECTION_CONFLICT" => {
            let path = stable_path(state)?;
            let collections = std::sync::Arc::clone(&state.collections);
            let local_analysis = std::sync::Arc::clone(&state.local_analysis);
            refresh_stable_collections(path, collections, local_analysis)?;
            write_stable_db(state)?
        }
        Err(error) => return Err(error),
    };
    Ok(CollectionDeleteResult {
        name: folder.name,
        stable_removed: true,
        deferred: false,
        written_folders: written.written_folders,
    })
}

/// Tauri 命令：删除收藏夹，同时清理其笔记本数据；参与 Stable 同步的收藏夹
/// 会同步把删除落到 collection.db（详见 `delete_collection_impl`）。
#[tauri::command(async)]
pub async fn delete_collection(
    folder_id: String,
    app: AppHandle,
) -> CommandResult<CollectionDeleteResult> {
    crate::infrastructure::tasks::blocking_io("delete_collection", move || {
        let state = app.state::<AppState>();

        delete_collection_impl(&folder_id, &state)
    })
    .await?
}
/// Tauri 命令：批量添加条目；未携带校验和的本地候选现场读取 .osu 文件计算 MD5。
#[tauri::command(async)]
pub async fn add_collection_entries(
    folder_id: String,
    mut candidates: Vec<CollectionCandidate>,
    app: AppHandle,
) -> CommandResult<()> {
    crate::infrastructure::tasks::blocking_io("add_collection_entries", move || {
        let state = app.state::<AppState>();

        for candidate in &mut candidates {
            if candidate.checksum.is_none()
                && let (Some(client), Some(resource_id)) = (
                    candidate.local_client,
                    candidate.local_resource_id.as_deref(),
                )
                && let Ok(path) = state.local_analysis.beatmap_file_path(client, resource_id)
                && let Ok(bytes) = fs::read(path)
            {
                candidate.checksum = Some(format!("{:x}", Md5::digest(bytes)));
            }
        }
        state.collections.add_entries(&folder_id, candidates)
    })
    .await?
}
/// Tauri 命令：从收藏夹移除单个条目。
#[tauri::command(async)]
pub async fn remove_collection_entry(
    folder_id: String,
    entry_id: String,
    app: AppHandle,
) -> CommandResult<()> {
    crate::infrastructure::tasks::blocking_io("remove_collection_entry", move || {
        let state = app.state::<AppState>();

        state.collections.remove_entry(&folder_id, &entry_id)
    })
    .await?
}

/// 把参与 stable 同步的收藏夹写回 `collection.db`（不含游戏运行检查，
/// 调用方自行判断是否延期）。磁盘指纹与内存指纹不一致（外部已修改）时
/// 报 `COLLECTION_CONFLICT`；落盘流程：写临时文件 → 旧库改名 `.db.bak` →
/// 原子替换，任一步失败回滚备份。成功后清除待写回标记与待落库的删除名单。
pub(super) fn write_stable_db(state: &AppState) -> CommandResult<CollectionWriteResult> {
    let path = stable_path(state)?;
    state.collections.update(|file| {
        let current = if path.is_file() {
            file_fingerprint(&path)?
        } else {
            String::new()
        };
        if file.stable_fingerprint.as_deref().unwrap_or("") != current {
            return Err(CommandError::new(
                "COLLECTION_CONFLICT",
                "游戏收藏夹已在 OPP 外被修改，请先刷新后再写回",
            ));
        }
        let (db, skipped_entries) = stable_db_for_write(file);
        let bytes = encode_stable_db(&db)?;
        let temporary = path.with_extension("db.tmp");
        fs::write(&temporary, bytes)?;
        let backup = if path.exists() {
            let backup = path.with_extension("db.bak");
            if backup.exists() {
                fs::remove_file(&backup)?;
            }
            fs::rename(&path, &backup)?;
            Some(backup)
        } else {
            None
        };
        if let Err(error) = fs::rename(&temporary, &path) {
            if let Some(backup) = &backup {
                let _ = fs::rename(backup, &path);
            }
            return Err(CommandError::from(error));
        }
        file.stable_fingerprint = Some(file_fingerprint(&path)?);
        file.refreshed_at = Some(Utc::now().to_rfc3339());
        for folder in &mut file.folders {
            if folder.participates_in_stable() {
                folder.pending_write = false;
            }
        }
        // 删除已随本次写回落进 collection.db，不再需要跳过合并。
        file.pending_stable_deletions.clear();
        Ok(CollectionWriteResult {
            written_folders: db.folders.len(),
            skipped_entries,
            backup_path: backup.map(|value| value.display().to_string()),
        })
    })
}

/// 安全备份并移走 `<stable_root>/osu!.db`（备份为 `osu!.db.opp-bak`），
/// 迫使 osu!stable 下次启动时执行一次完整全量 `Songs/` 重建扫描，避免程序直接解压的
/// 新曲包目录出现「扫入 folderCount 但不入 beatmapCount 导致收藏夹判空」（缺陷 B）。
/// 仅在本次确有新曲包解压进 `Songs/` 且游戏未运行时调用；不影响分数库 `scores.db`。
pub(super) fn stage_osu_db_for_rebuild(stable_root: &Path) -> CommandResult<bool> {
    let db_path = stable_root.join("osu!.db");
    if !db_path.is_file() {
        return Ok(false);
    }
    let backup_path = stable_root.join("osu!.db.opp-bak");
    if backup_path.exists() {
        fs::remove_file(&backup_path)?;
    }
    fs::rename(&db_path, &backup_path)?;
    Ok(true)
}

/// Tauri 命令：把参与 stable 同步的收藏夹写回 `collection.db`。
/// 前置校验：游戏运行中拒绝；其余逻辑见 `write_stable_db`。
/// 可选参数：
/// - `rebuild_osu_db`：本次新解压曲包进 `Songs/` 后置为 `true`，备份移走 `osu!.db` 触发全量入库；
/// - `launch_stable`：写回完成后自动启动 osu!stable 完成入库与加载。
#[tauri::command(async)]
pub fn write_stable_collections(
    rebuild_osu_db: Option<bool>,
    launch_stable: Option<bool>,
    state: State<'_, AppState>,
    app: AppHandle,
) -> CommandResult<CollectionWriteResult> {
    ensure_collection_task_active(&state)?;
    let written = write_stable_for_download(
        &state,
        rebuild_osu_db.unwrap_or(false),
        launch_stable.unwrap_or(false),
    )?;
    crate::features::online_beatmaps::complete_deferred_writes(&app, written.written_folders);
    Ok(written)
}

pub(crate) fn write_stable_for_download(
    state: &AppState,
    rebuild_osu_db: bool,
    launch_stable: bool,
) -> CommandResult<CollectionWriteResult> {
    let mut span =
        logger_global().map(|logger| logger.operation("collections", "write_stable_collections"));
    if stable_game_running(state)? {
        return Err(CommandError::new(
            "GAME_RUNNING",
            "请关闭 osu!stable 后再写回收藏夹",
        ));
    }
    let path = stable_path(state)?;
    let stable_root = path.parent().map(Path::to_path_buf);
    let result = write_stable_db(state)?;

    let mut rebuilt = false;
    if rebuild_osu_db && let Some(root) = stable_root.as_deref() {
        rebuilt = stage_osu_db_for_rebuild(root)?;
    }

    let mut launched = false;
    if launch_stable
        && let Some(root) = stable_root.as_deref()
        && let Some(exe) =
            crate::features::game_session::executable(LocalClient::Stable, &root.to_string_lossy())
    {
        let mut command = std::process::Command::new(&exe);
        command.current_dir(root);
        match command.spawn() {
            Ok(_) => launched = true,
            Err(error) => {
                if let Some(ref s) = span {
                    s.warn(
                        format!("写回成功但自动启动 osu!stable 失败：{error}"),
                        Some(serde_json::json!({ "executable": exe.display().to_string() })),
                    );
                }
            }
        }
    }

    if let Some(ref mut s) = span {
        s.finish_ok(Some(serde_json::json!({
            "written_folders": result.written_folders,
            "skipped_entries": result.skipped_entries,
            "rebuilt_osu_db": rebuilt,
            "launched_stable": launched,
        })));
    }
    Ok(result)
}

/// 写出 lazer 设置导向需要的三个文件：`collection.db` 与两个空 cfg。
///
/// lazer 用「目录里有没有配置文件」判断这是不是一个 osu! 安装目录；社区实现
/// 分别用过 `osu!.import.cfg` 与 `osu!.user.cfg`，两个都写，覆盖两种检查。
pub(super) fn write_lazer_import_files(db: &StableDb, target: &Path) -> CommandResult<()> {
    fs::write(target.join("collection.db"), encode_stable_db(db)?)?;
    fs::write(target.join("osu!.import.cfg"), b"")?;
    fs::write(target.join("osu!.user.cfg"), b"")?;
    Ok(())
}

/// 校验并归一化导出目录：空值或真实 osu! 游戏安装目录均直接拒绝，防止覆盖游戏本体数据。
pub(super) fn resolve_lazer_export_dir(directory: &str) -> CommandResult<PathBuf> {
    let trimmed = directory.trim();
    if trimmed.is_empty() {
        return Err(CommandError::new("INVALID_DIRECTORY", "请选择一个导出目录"));
    }
    let path = PathBuf::from(trimmed);
    if path.join("osu!.exe").is_file() || path.join("client.realm").is_file() {
        return Err(CommandError::new(
            "INVALID_DIRECTORY",
            "请不要直接选择 osu! 安装目录作为导出目录，请新建或选择一个空文件夹。",
        ));
    }
    Ok(path)
}

/// 只保留 `folder_ids` 指定的收藏夹，构造待导出的 `StableDb` 并取出全部校验和。
///
/// 导出给 lazer 生成的是独立离线导入包，不触碰 osu!stable 的同步状态，因此按用户
/// 显式勾选的 `folder_ids` 原样写入，不因 `stable_sync == false`（赛事图池）或
/// `source == Lazer`（跨机打包迁移）而静默丢弃收藏夹。
pub(super) fn selected_stable_db(
    file: &super::service::CollectionFile,
    folder_ids: &[String],
) -> (StableDb, usize, BTreeSet<String>) {
    let wanted = folder_ids
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let (db, skipped_entries) = folders_to_stable_db(
        file.stable_version.unwrap_or(20200101),
        file.folders
            .iter()
            .filter(|folder| wanted.contains(folder.id.as_str())),
    );
    let checksums = db
        .folders
        .iter()
        .flat_map(|collection| collection.checksums.iter().cloned())
        .collect::<BTreeSet<_>>();
    (db, skipped_entries, checksums)
}

/// 递归复制目录内容到目标位置；同名文件直接覆盖。
pub(super) fn copy_directory(source: &Path, target: &Path) -> CommandResult<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let destination = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_directory(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), &destination)?;
        }
    }
    Ok(())
}

/// Tauri 命令：把所选收藏夹连同谱面一起导出成 lazer 设置向导可导入的目录。
///
/// 目录结构对齐一个 stable 安装：`collection.db` + 空的 `osu!.import.cfg` /
/// `osu!.user.cfg` + `Songs/<谱面集目录>/`。lazer 的「从之前的 osu! 安装导入」
/// 会先导入 `Songs` 里的谱面、再按名称合并 `collection.db`，所以用户只需走一次
/// 设置向导，不需要为谱面单独操作。
///
/// 谱面来源支持两路汇合：
/// 1. 本次导出前刚下载的 `.osz` 曲包（`archive_paths`）：校验后直接解压进 `<导出目录>/Songs/`，
///    同时把 `.osu` 的精确 MD5 回填到所选收藏夹（不依赖本地安装 osu!stable）；
/// 2. OPP 本地索引里按 MD5 命中的已有谱面：整目录复制进 `<导出目录>/Songs/`。
/// 两路都找不到的难度计入 `missing_maps` 由界面提示。
#[tauri::command]
pub async fn export_lazer_bundle(
    directory: String,
    folder_ids: Vec<String>,
    archive_paths: Option<Vec<String>>,
    delete_archives: Option<bool>,
    app: AppHandle,
) -> CommandResult<LazerExportResult> {
    crate::infrastructure::tasks::blocking_io("export_lazer_bundle", move || {
        let mut span =
            logger_global().map(|logger| logger.operation("collections", "export_lazer_bundle"));
        let target = resolve_lazer_export_dir(&directory)?;
        fs::create_dir_all(&target)?;
        let songs_root = target.join("Songs");
        let state = app.state::<AppState>();

        let archives = archive_paths.unwrap_or_default();
        let should_delete = delete_archives.unwrap_or(true);
        let extracted =
            downloads::extract_archives_for_bundle(&songs_root, &archives, should_delete)?;
        if !extracted.downloaded.is_empty() || !extracted.legacy_maps.is_empty() {
            let selected = folder_ids.iter().cloned().collect::<HashSet<_>>();
            state.collections.update(|file| {
                downloads::apply_downloaded_maps(
                    file,
                    &selected,
                    &extracted.downloaded,
                    &extracted.legacy_maps,
                    false,
                );
                Ok(())
            })?;
        }

        let (db, skipped_entries, checksums) = {
            let file = state
                .collections
                .value
                .lock()
                .map_err(|_| CommandError::new("COLLECTION_STATE_ERROR", "收藏夹状态不可用"))?;
            selected_stable_db(&file, &folder_ids)
        };
        write_lazer_import_files(&db, &target)?;

        // 已经随 archive_paths 解压进导出目录的难度无需再从本地索引复制；
        // 未配置 Stable 索引的纯 lazer 用户查本地索引失败时退回空表，不阻断导出。
        let remaining_checksums = checksums
            .iter()
            .filter(|checksum| !extracted.extracted_checksums.contains(checksum.as_str()))
            .cloned()
            .collect::<BTreeSet<_>>();
        let paths = if remaining_checksums.is_empty() {
            std::collections::BTreeMap::new()
        } else {
            state
                .local_analysis
                .beatmap_paths_by_md5(LocalClient::Stable, &remaining_checksums)
                .unwrap_or_default()
        };
        let missing_maps = remaining_checksums.len().saturating_sub(paths.len());
        // 同一谱面集的所有难度共用一个目录，按父目录去重后整目录复制。
        let mut sets = BTreeSet::<PathBuf>::new();
        for path in paths.values() {
            if let Some(parent) = Path::new(path).parent() {
                sets.insert(parent.to_path_buf());
            }
        }
        let mut copied_sets = extracted.extracted_sets;
        for source in &sets {
            let Some(name) = source.file_name() else {
                continue;
            };
            let destination = songs_root.join(name);
            if destination.exists() || copy_directory(source, &destination).is_ok() {
                copied_sets += 1;
            }
        }
        let result = LazerExportResult {
            written_folders: db.folders.len(),
            skipped_entries,
            copied_sets,
            missing_maps,
            directory: target.display().to_string(),
        };
        if let Some(ref mut s) = span {
            s.finish_ok(Some(serde_json::json!({
                "written_folders": result.written_folders,
                "copied_sets": result.copied_sets,
                "extracted_sets": extracted.extracted_sets,
                "deleted_archives": extracted.deleted_archives,
                "missing_maps": result.missing_maps,
                "skipped_entries": result.skipped_entries,
            })));
        }
        Ok(result)
    })
    .await?
}

/// Tauri 命令：让指定收藏夹开始参与 `collection.db` 写回。
#[tauri::command]
pub async fn enable_collection_stable_sync(folder_id: String, app: AppHandle) -> CommandResult<()> {
    crate::infrastructure::tasks::blocking_io("enable_collection_stable_sync", move || {
        let state = app.state::<AppState>();
        state.collections.enable_stable_sync(&folder_id)
    })
    .await?
}

/// 从内部状态构造待写回 osu!stable 的 `StableDb`：仅包含参与 Stable 同步的文件夹，
/// 空校验和的条目跳过并计数，版本号沿用解析值。
pub(super) fn stable_db_for_write(file: &super::service::CollectionFile) -> (StableDb, usize) {
    folders_to_stable_db(
        file.stable_version.unwrap_or(20200101),
        file.folders
            .iter()
            .filter(|folder| folder.participates_in_stable()),
    )
}

/// 将指定收藏夹集合编码为 `StableDb`：空校验和的条目跳过并计数；
/// 同名文件夹合并为单个收藏夹（osu! 按名称索引收藏夹，collection.db 中出现
/// 重复名称时游戏会在该条目处中断加载，此项及其后的收藏夹全部丢失；
/// 合并时成员按校验和取并集，保留首次出现顺序）。
fn folders_to_stable_db<'a>(
    version: i32,
    folders: impl Iterator<Item = &'a CollectionFolder>,
) -> (StableDb, usize) {
    let mut skipped_entries = 0usize;
    let mut merged: Vec<(StableCollection, HashSet<String>)> = Vec::new();
    let mut index_by_name: HashMap<&str, usize> = HashMap::new();
    for folder in folders {
        let index = *index_by_name
            .entry(folder.name.as_str())
            .or_insert_with(|| {
                merged.push((
                    StableCollection {
                        name: folder.name.clone(),
                        checksums: Vec::new(),
                    },
                    HashSet::new(),
                ));
                merged.len() - 1
            });
        let (collection, seen) = &mut merged[index];
        for entry in &folder.entries {
            match entry
                .checksum
                .as_deref()
                .filter(|checksum| !checksum.is_empty())
            {
                Some(checksum) => {
                    if seen.insert(checksum.to_string()) {
                        collection.checksums.push(checksum.to_string());
                    }
                }
                None => skipped_entries += 1,
            }
        }
    }
    let folders = merged
        .into_iter()
        .map(|(collection, _)| collection)
        .collect::<Vec<_>>();
    let db = StableDb { version, folders };
    (db, skipped_entries)
}
