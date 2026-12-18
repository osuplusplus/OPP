//! 曲包导入：校验 .osz 并解压进 osu!stable 的 Songs 目录。

use std::{
    fs,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use md5::{Digest, Md5};

use crate::tools::archive_guard::is_suspicious_compression_ratio;
use crate::{
    error::{CommandError, CommandResult},
    features::local_analysis::LocalClient,
    state::AppState,
};

/// 协作式取消检查：长任务在各阶段开始前轮询，取消标志已置位则返回
/// `COLLECTION_TASK_CANCELLED`。
pub(crate) fn check_cancel(cancel: &AtomicBool) -> CommandResult<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(CommandError::new(
            "COLLECTION_TASK_CANCELLED",
            "收藏夹同步已取消",
        ))
    } else {
        Ok(())
    }
}

// 曲包处理防护上限：数量、单包与累计体积、文件数、压缩比，拦截异常归档与解压炸弹。
// 压缩比阈值与受限拷贝工具由 tools::archive_guard 统一提供（皮肤包、镜像
// 元数据读取共用同一套阈值）。
pub(crate) const MAX_INSTALL_ARCHIVES: usize = 500;
pub(crate) const MAX_ARCHIVE_COMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
pub(crate) const MAX_ARCHIVE_FILES: usize = 10_000;
pub(crate) const MAX_OSU_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const MAX_INSTALL_EXPANDED_BYTES: u64 = 1024 * 1024 * 1024;

/// 从 .osz 内 .osu 文件解析出的谱面信息与按文件字节计算的 MD5，用于回填收藏条目。
#[derive(Debug, Clone)]
pub(crate) struct DownloadedBeatmap {
    pub(crate) beatmapset_id: Option<i32>,
    pub(crate) checksum: String,
    pub(crate) ruleset: Option<String>,
    pub(crate) difficulty_name: String,
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) creator: String,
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
pub(crate) fn parse_archive_beatmap(bytes: &[u8]) -> (Option<i32>, DownloadedBeatmap) {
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

pub(crate) fn read_archive_maps(
    archive: &mut zip::ZipArchive<BufReader<fs::File>>,
    cancel: &AtomicBool,
    remaining: &mut u64,
) -> CommandResult<Vec<(Option<i32>, DownloadedBeatmap)>> {
    let mut maps = Vec::new();
    for index in 0..archive.len() {
        check_cancel(cancel)?;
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
pub(crate) fn extract_into_songs(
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
            check_cancel(cancel)?;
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
        check_cancel(cancel)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::collections::downloads::stable_state_with_db;

    /// 下载的 .osu 元数据应产出完整候选（含内容 MD5 checksum 与 Unicode 标题）。
    #[test]
    fn downloaded_beatmap_metadata_supplies_collection_checksum() {
        let bytes = br#"osu file format v14

[General]
Mode:3

[Metadata]
Title:Test Song
TitleUnicode:Unicode Title
Artist:Test Artist
Creator:Mapper
Version:Another
BeatmapID:456
BeatmapSetID:123
"#;
        let (beatmap_id, parsed) = parse_archive_beatmap(bytes);
        assert_eq!(beatmap_id, Some(456));
        assert_eq!(parsed.beatmapset_id, Some(123));
        assert_eq!(parsed.ruleset.as_deref(), Some("mania"));
        assert_eq!(parsed.title, "Unicode Title");
        assert_eq!(parsed.difficulty_name, "Another");
        assert_eq!(parsed.checksum, format!("{:x}", Md5::digest(bytes)));
    }

    /// 2014 前的老 .osu 元数据没有任何 ID 字段：难度 ID 解析为 None，
    /// 但标题/难度名/MD5 仍可用于条目回填。
    #[test]
    fn legacy_beatmap_without_ids_still_supplies_title_and_checksum() {
        let bytes = br#"osu file format v5

[Metadata]
Title:Mythologia's End
Artist:Hatsune Miku
Creator:val0108
Version:Myth0108ia
"#;
        let (beatmap_id, parsed) = parse_archive_beatmap(bytes);
        assert_eq!(beatmap_id, None);
        assert_eq!(parsed.beatmapset_id, None);
        assert_eq!(parsed.title, "Mythologia's End");
        assert_eq!(parsed.difficulty_name, "Myth0108ia");
        assert_eq!(parsed.checksum, format!("{:x}", Md5::digest(bytes)));
    }

    /// 批量导入按实际解压字节的累计预算干净停止：预算耗尽后剩余曲包不处理、
    /// 不留半成品目录；正常预算下全部导入；已解压谱面集在续传时被跳过。
    #[tokio::test]
    async fn import_batch_stops_cleanly_at_cumulative_budget() {
        let data = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let state = stable_state_with_db(data.path(), source.path(), vec![]).await;
        let make_osz = |set_id: i32| {
            let path = data.path().join(format!("{set_id} Set.osz"));
            let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            archive
                .start_file("chart.osu", zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(
                &mut archive,
                format!("osu file format v14\n[Metadata]\nTitle:Set\nBeatmapID:{set_id}01\nBeatmapSetID:{set_id}\n").as_bytes(),
            )
            .unwrap();
            archive
                .start_file("audio.mp3", zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut archive, b"fake-mp3-bytes").unwrap();
            archive.finish().unwrap();
            path.to_string_lossy().into_owned()
        };
        let paths = vec![make_osz(700001), make_osz(700002)];
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let songs = source.path().join("Songs");
        let song_names = || -> Vec<String> {
            fs::read_dir(&songs)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        };

        // 预算为 1 字节：任何包都放不下第一个文件，全部按单个失败记录，
        // 且不留下 .opp- 半成品目录。
        let (handled, failures) = import_archives_with_budget(&state, &paths, &cancel, 1).unwrap();
        assert_eq!(handled, 0);
        assert_eq!(failures.len(), 2);
        assert!(song_names().iter().all(|name| !name.starts_with(".opp-")));
        assert!(song_names().iter().all(|name| !name.starts_with("7000")));

        // 恰好差一个字节才够两包（每张 .osu 预读和解压各一次）。
        let chart_bytes =
            b"osu file format v14\n[Metadata]\nTitle:Set\nBeatmapID:70000101\nBeatmapSetID:700001\n"
                .len() as u64;
        let per_set = chart_bytes * 2 + b"fake-mp3-bytes".len() as u64;
        let (handled, failures) =
            import_archives_with_budget(&state, &paths, &cancel, per_set * 2 - 1).unwrap();
        assert_eq!(handled, 1);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].contains("700002"));
        let names = song_names();
        assert_eq!(names.len(), 1);
        assert!(names[0].starts_with("700001"));

        // 正常预算：两个曲包都导入成功。
        let (handled, failures) =
            import_archives_with_budget(&state, &paths, &cancel, 1024 * 1024).unwrap();
        assert_eq!(handled, 2);
        assert!(failures.is_empty());
        let names = song_names();
        assert!(names.iter().any(|name| name.starts_with("700001")));
        assert!(names.iter().any(|name| name.starts_with("700002")));

        // 预算为 0：未处理任何包即干净停止，且已导入内容不受影响。
        let (handled, failures) = import_archives_with_budget(&state, &paths, &cancel, 0).unwrap();
        assert_eq!(handled, 0);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].contains("累计展开体积上限"));
        let names_after = song_names();
        assert_eq!(names_after.len(), names.len());
    }

    #[tokio::test]
    async fn import_batch_charges_failed_extraction_and_previews() {
        let data = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let state = stable_state_with_db(data.path(), source.path(), vec![]).await;
        let make_osz = |id: u32, entries: &[(&str, usize)]| {
            let path = data.path().join(format!("{id}.osz"));
            let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            for &(name, size) in entries {
                archive
                    .start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                std::io::Write::write_all(&mut archive, &vec![b'a'; size]).unwrap();
            }
            archive.finish().unwrap();
            path.to_string_lossy().into_owned()
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let songs = source.path().join("Songs");
        // 首包在预读或解压中途失败，已读的 6 字节不能退还给需要 5 字节的次包。
        for entries in [[("a.osu", 6), ("b.osu", 5)], [("a.mp3", 6), ("b.mp3", 5)]] {
            let paths = [make_osz(701, &entries), make_osz(702, &[("c.mp3", 5)])];
            let (handled, failures) =
                import_archives_with_budget(&state, &paths, &cancel, 10).unwrap();
            assert_eq!(handled, 0);
            assert_eq!(failures.len(), 2);
            assert!(failures.iter().all(|error| error.contains("累计展开体积")));
            assert_eq!(fs::read_dir(&songs).unwrap().count(), 0);
        }
    }

    /// 篡改中央目录，分别验证少报大小和读完才发现的 CRC 错误都会扣除已读字节。
    #[tokio::test]
    async fn import_batch_charges_corrupt_entry_streams() {
        let data = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let state = stable_state_with_db(data.path(), source.path(), vec![]).await;
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer
            .start_file("audio.mp3", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut writer, b"123456").unwrap();
        let valid = writer.finish().unwrap().into_inner();
        let header = valid
            .windows(4)
            .position(|window| window == b"PK\x01\x02")
            .unwrap();
        let bad = data.path().join("703.osz");
        let good = data.path().join("704.osz");
        fs::write(&good, &valid).unwrap();
        let paths = [
            bad.to_string_lossy().into_owned(),
            good.to_string_lossy().into_owned(),
        ];
        for offset in [24, 16] {
            let mut corrupt = valid.clone();
            if offset == 24 {
                // 声明为 5，实际读到第 6 字节时失败。
                corrupt[header + offset] = 5;
            } else {
                corrupt[header + offset] ^= 1;
            }
            fs::write(&bad, corrupt).unwrap();
            let (handled, failures) =
                import_archives_with_budget(&state, &paths, &cancel, 11).unwrap();
            assert_eq!(handled, 0);
            assert_eq!(failures.len(), 2);
            assert!(failures[1].contains("累计展开体积"));
            assert_eq!(
                fs::read_dir(source.path().join("Songs")).unwrap().count(),
                0
            );
        }
    }
}
