//! 从 .zip/.osz 压缩包导入收藏夹：遍历包内 .osu 文件解析元数据，
//! 生成候选条目并创建一个新的 OPP 收藏夹。
use std::{fs, path::Path};

use md5::{Digest, Md5};
use tauri::State;
use zip::ZipArchive;

use super::{CollectionCandidate, CollectionFolder};
use crate::tools::archive_guard::read_limited;
use crate::{
    error::{CommandError, CommandResult},
    state::AppState,
};

// 导入上限：条目数、单个 .osu 体积与 .osu 总体积，防超大曲包与解压炸弹。
const MAX_ARCHIVE_ENTRIES: usize = 5_000;
const MAX_OSU_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TOTAL_OSU_BYTES: u64 = 64 * 1024 * 1024;

/// 导入限额参数；生产路径用上方常量，测试可注入小限额验证实际字节记账。
#[derive(Clone, Copy)]
struct ArchiveImportLimits {
    max_entries: usize,
    max_osu_bytes: u64,
    max_total_bytes: u64,
}

/// 遍历压缩包内 `.osu` 文件生成候选条目。
///
/// 单文件与累计预算按**实际读取字节**记账：中央目录声明的 `size` 可以
/// 造假（声明的比实际数据流小），读取按 `read_limited` 截断并复核长度，
/// `Vec` 也不再按声明大小预分配内存。
fn read_osu_candidates<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    limits: ArchiveImportLimits,
) -> CommandResult<Vec<CollectionCandidate>> {
    if archive.len() > limits.max_entries {
        return Err(CommandError::new(
            "BEATMAP_ARCHIVE_TOO_LARGE",
            "压缩包条目过多",
        ));
    }
    let mut candidates = Vec::new();
    let mut total_bytes = 0_u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            CommandError::new(
                "INVALID_BEATMAP_ARCHIVE",
                format!("读取压缩包失败：{error}"),
            )
        })?;
        if !entry.name().to_ascii_lowercase().ends_with(".osu") || entry.is_dir() {
            continue;
        }
        let bytes = read_limited(&mut entry, limits.max_osu_bytes).map_err(|error| {
            CommandError::new(
                "BEATMAP_ARCHIVE_READ_FAILED",
                format!("读取谱面文件失败：{error}"),
            )
        })?;
        let actual = bytes.len() as u64;
        if actual > limits.max_osu_bytes
            || total_bytes.saturating_add(actual) > limits.max_total_bytes
        {
            return Err(CommandError::new(
                "BEATMAP_ARCHIVE_TOO_LARGE",
                "压缩包内谱面文件过大",
            ));
        }
        total_bytes += actual;
        if let Some(candidate) = parse_osu_candidate(&bytes) {
            candidates.push(candidate);
        }
    }
    Ok(candidates)
}

#[tauri::command]
pub async fn import_collection_archive(
    path: String,
    state: State<'_, AppState>,
) -> CommandResult<CollectionFolder> {
    let collections = state.collections.clone();
    crate::infrastructure::tasks::background("import_collection_archive", move || {
        let path = Path::new(&path);
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if !matches!(extension.to_ascii_lowercase().as_str(), "zip" | "osz") {
            return Err(CommandError::new(
                "INVALID_BEATMAP_ARCHIVE",
                "请选择 .zip 或 .osz 压缩包",
            ));
        }
        let file = fs::File::open(path).map_err(|error| {
            CommandError::new(
                "BEATMAP_ARCHIVE_OPEN_FAILED",
                format!("无法打开压缩包：{error}"),
            )
        })?;
        let mut archive = ZipArchive::new(file).map_err(|error| {
            CommandError::new(
                "INVALID_BEATMAP_ARCHIVE",
                format!("压缩包格式无效：{error}"),
            )
        })?;
        let candidates = read_osu_candidates(
            &mut archive,
            ArchiveImportLimits {
                max_entries: MAX_ARCHIVE_ENTRIES,
                max_osu_bytes: MAX_OSU_BYTES,
                max_total_bytes: MAX_TOTAL_OSU_BYTES,
            },
        )?;
        if candidates.is_empty() {
            return Err(CommandError::new(
                "EMPTY_BEATMAP_ARCHIVE",
                "压缩包中没有可识别的 .osu 谱面",
            ));
        }

        // 收藏夹名取压缩包文件名（去扩展名），失败时回退为固定名称。
        let name = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("导入曲包");
        let folder = collections.create(name, "本地压缩包")?;
        // 任一条目写入失败则删除刚创建的收藏夹，避免留下空壳。
        if let Err(error) = collections.add_entries(&folder.id, candidates) {
            let _ = collections.delete(&folder.id);
            return Err(error);
        }
        collections.folder(&folder.id)
    })
    .await?
}

/// 从 .osu 文件字节解析候选条目；缺难度名（`Version`）视为无效返回 `None`。
///
/// `checksum` 按游戏语义取文件内容的 MD5；标题/艺人优先使用 Unicode 字段；
/// `Mode` 数字映射为 OPP 内部使用的 ruleset 字符串。
fn parse_osu_candidate(bytes: &[u8]) -> Option<CollectionCandidate> {
    let text = decode_osu(bytes);
    let mut section = "";
    let mut metadata = std::collections::HashMap::new();
    let mut general = std::collections::HashMap::new();
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.starts_with('[') && line.ends_with(']') {
            section = &line[1..line.len() - 1];
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match section {
            "Metadata" => {
                metadata.insert(key.trim().to_string(), value.trim().to_string());
            }
            "General" => {
                general.insert(key.trim().to_string(), value.trim().to_string());
            }
            _ => {}
        }
    }
    let difficulty_name = metadata.get("Version")?.trim().to_string();
    let checksum = format!("{:x}", Md5::digest(bytes));
    Some(CollectionCandidate {
        beatmap_id: parse_positive(metadata.get("BeatmapID")),
        beatmapset_id: parse_positive(metadata.get("BeatmapSetID")),
        checksum: Some(checksum),
        ruleset: Some(
            match general.get("Mode").map(String::as_str).unwrap_or("0") {
                "1" => "taiko",
                "2" => "fruits",
                "3" => "mania",
                _ => "osu",
            }
            .to_string(),
        ),
        difficulty_name,
        title: metadata
            .get("TitleUnicode")
            .filter(|value| !value.is_empty())
            .or_else(|| metadata.get("Title"))
            .cloned()
            .unwrap_or_else(|| "未命名谱面".into()),
        artist: metadata
            .get("ArtistUnicode")
            .filter(|value| !value.is_empty())
            .or_else(|| metadata.get("Artist"))
            .cloned()
            .unwrap_or_default(),
        creator: metadata.get("Creator").cloned().unwrap_or_default(),
        local_client: None,
        local_resource_id: None,
    })
}

/// 仅接受正整数：未上传/匿名谱面的 `BeatmapID` 常见为 0 或 -1，需过滤掉。
fn parse_positive(value: Option<&String>) -> Option<i32> {
    value?.parse().ok().filter(|number| *number > 0)
}

/// 按优先级解码 .osu 文本：UTF-16 BOM → UTF-8 → chardetng 编码猜测，
/// 兼容旧版客户端写出的本地编码谱面。
fn decode_osu(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xff, 0xfe]) {
        return encoding_rs::UTF_16LE.decode(&bytes[2..]).0.into_owned();
    }
    if bytes.starts_with(&[0xfe, 0xff]) {
        return encoding_rs::UTF_16BE.decode(&bytes[2..]).0.into_owned();
    }
    if let Ok(value) = std::str::from_utf8(bytes) {
        return value.to_string();
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    detector.guess(None, true).decode(bytes).0.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use zip::write::SimpleFileOptions;

    fn osu_payload(id: u32) -> Vec<u8> {
        format!(
            "osu file format v14\n[General]\nMode:0\n[Metadata]\nTitle:Song\nArtist:Artist\nCreator:Mapper\nVersion:Insane\nBeatmapID:{id}\nBeatmapSetID:34\n"
        )
        .into_bytes()
    }

    fn build_zip(entries: &[(&str, &[u8])]) -> std::io::Cursor<Vec<u8>> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap()
    }

    fn small_limits(max_osu: u64, max_total: u64) -> ArchiveImportLimits {
        ArchiveImportLimits {
            max_entries: 100,
            max_osu_bytes: max_osu,
            max_total_bytes: max_total,
        }
    }

    #[test]
    fn parses_archive_beatmap_metadata() {
        let candidate = parse_osu_candidate(b"osu file format v14\n[General]\nMode:3\n[Metadata]\nTitle:Song\nArtist:Artist\nCreator:Mapper\nVersion:Insane\nBeatmapID:12\nBeatmapSetID:34\n").unwrap();
        assert_eq!(candidate.beatmap_id, Some(12));
        assert_eq!(candidate.beatmapset_id, Some(34));
        assert_eq!(candidate.ruleset.as_deref(), Some("mania"));
        assert_eq!(candidate.difficulty_name, "Insane");
    }

    #[test]
    fn reads_normal_archive_within_limits() {
        let payload = osu_payload(1);
        let mut zip = ZipArchive::new(build_zip(&[
            ("a.osu", &payload),
            ("audio.mp3", b"id3"),
            ("b.osu", &payload),
        ]))
        .unwrap();
        let candidates =
            read_osu_candidates(&mut zip, small_limits(1024, 4096)).expect("candidates");
        assert_eq!(candidates.len(), 2);
        assert!(
            candidates
                .iter()
                .all(|entry| entry.beatmapset_id == Some(34))
        );
    }

    #[test]
    fn rejects_entries_over_per_file_actual_budget() {
        let payload = osu_payload(1);
        let mut zip = ZipArchive::new(build_zip(&[("a.osu", &payload)])).unwrap();
        let error = read_osu_candidates(&mut zip, small_limits(16, 4096))
            .expect_err("entry over per-file budget");
        assert_eq!(error.code, "BEATMAP_ARCHIVE_TOO_LARGE");
    }

    // 累计预算按实际读取字节记账：两个小文件各自合法，合计超出总预算即拒绝。
    #[test]
    fn rejects_when_actual_cumulative_budget_is_exceeded() {
        let payload = osu_payload(1);
        let per_entry = payload.len() as u64;
        let mut zip =
            ZipArchive::new(build_zip(&[("a.osu", &payload), ("b.osu", &payload)])).unwrap();
        // 总预算只够一个条目：第二个条目按实际字节累计后超限。
        let error = read_osu_candidates(&mut zip, small_limits(1024, per_entry))
            .expect_err("cumulative budget exceeded");
        assert_eq!(error.code, "BEATMAP_ARCHIVE_TOO_LARGE");

        // 总预算刚好覆盖两个条目时放行。
        let mut zip =
            ZipArchive::new(build_zip(&[("a.osu", &payload), ("b.osu", &payload)])).unwrap();
        let candidates =
            read_osu_candidates(&mut zip, small_limits(1024, per_entry * 2)).expect("within");
        assert_eq!(candidates.len(), 2);
    }

    #[test]
    fn rejects_archives_over_entry_count() {
        let payload = osu_payload(1);
        let mut zip =
            ZipArchive::new(build_zip(&[("a.osu", &payload), ("b.osu", &payload)])).unwrap();
        let limits = ArchiveImportLimits {
            max_entries: 1,
            max_osu_bytes: 1024,
            max_total_bytes: 4096,
        };
        let error = read_osu_candidates(&mut zip, limits).expect_err("too many entries");
        assert_eq!(error.code, "BEATMAP_ARCHIVE_TOO_LARGE");
    }
}
