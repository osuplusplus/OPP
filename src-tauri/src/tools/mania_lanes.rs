//! Losslessly edit native mania .osu text except for the explicitly changed fields.

use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use serde::Serialize;

const MAX_CHART_BYTES: u64 = 16 * 1024 * 1024;
const MAX_KEYS: usize = 18;
const INVALID_CHART: &str = "谱面缺少有效的模式、键数或难度名";
const INVALID_NOTE: &str = "谱面包含无效的 Mania 音符";

#[derive(Serialize)]
pub struct ManiaLaneChart {
    key_count: usize,
    note_counts: Vec<usize>,
    difficulty: String,
}

struct Chart<'a> {
    info: ManiaLaneChart,
    source: &'a str,
    key_line: usize,
    version_line: usize,
    id_line: Option<usize>,
    note_lanes: Vec<(usize, usize)>,
}

fn unique_field<'a>(
    slot: &mut Option<(usize, &'a str)>,
    index: usize,
    value: &'a str,
) -> Result<(), &'static str> {
    if slot.replace((index, value.trim())).is_some() {
        return Err(INVALID_CHART);
    }
    Ok(())
}

fn note_lane(note: &str, keys: usize) -> Result<usize, &'static str> {
    let mut fields = note.splitn(6, ',');
    let mut number = || {
        fields
            .next()
            .and_then(|part| part.trim().parse::<i32>().ok())
            .ok_or(INVALID_NOTE)
    };
    let x = number()?;
    let _y = number()?;
    let time = number()?;
    let kind = number()? & (1 | 2 | 8 | 128);
    let _sound = number()?;
    let params = fields.next().unwrap_or_default();
    if kind != 1 && kind != 128 {
        return Err(INVALID_NOTE);
    }
    if kind == 128
        && !params
            .split(':')
            .next()
            .and_then(|field| field.trim().parse::<i32>().ok())
            .is_some_and(|end| end >= time)
    {
        return Err(INVALID_NOTE);
    }
    // The legacy playfield is 512 units wide. Clamp boundary coordinates to the edge lanes.
    Ok((x.clamp(0, 511) as usize * keys) / 512)
}

impl<'a> Chart<'a> {
    fn parse(source: &'a str) -> Result<Self, &'static str> {
        if !source.lines().next().is_some_and(|line| {
            line.trim_start_matches('\u{feff}')
                .starts_with("osu file format v")
        }) {
            return Err("请选择有效的 .osu 谱面文件");
        }
        let mut section = "";
        let (mut mode, mut keys, mut version, mut beatmap_id) = (None, None, None, None);
        let mut notes = Vec::new();
        for (index, line) in source.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            if let Some(name) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                section = name;
                continue;
            }
            if section == "HitObjects" {
                notes.push((index, line));
            } else if let Some((field, value)) = line.split_once(':') {
                match (section, field.trim()) {
                    ("General", "Mode") => unique_field(&mut mode, index, value)?,
                    ("Difficulty", "CircleSize") => unique_field(&mut keys, index, value)?,
                    ("Metadata", "Version") => unique_field(&mut version, index, value)?,
                    ("Metadata", "BeatmapID") => unique_field(&mut beatmap_id, index, value)?,
                    _ => {}
                }
            }
        }
        if mode.map(|(_, value)| value) != Some("3") {
            return Err("仅支持原生 osu!mania 谱面（Mode: 3）");
        }
        let (key_line, raw_keys) = keys.ok_or(INVALID_CHART)?;
        let key_count = raw_keys
            .parse::<f64>()
            .ok()
            .filter(|value| value.fract() == 0.0 && (1.0..=MAX_KEYS as f64).contains(value))
            .ok_or(INVALID_CHART)? as usize;
        let (version_line, difficulty) = version.ok_or(INVALID_CHART)?;
        if notes.is_empty() {
            return Err("谱面没有可转换的音符");
        }
        let mut note_counts = vec![0; key_count];
        let note_lanes = notes
            .into_iter()
            .map(|(index, note)| {
                let lane = note_lane(note, key_count)?;
                note_counts[lane] += 1;
                Ok((index, lane))
            })
            .collect::<Result<_, &'static str>>()?;
        Ok(Self {
            info: ManiaLaneChart {
                key_count,
                note_counts,
                difficulty: difficulty.to_owned(),
            },
            source,
            key_line,
            version_line,
            id_line: beatmap_id.map(|(index, _)| index),
            note_lanes,
        })
    }

    fn reduce(&self, keep: &[usize]) -> Result<(String, String), &'static str> {
        let new_count = keep.len();
        if new_count == 0
            || new_count >= self.info.key_count
            || keep
                .iter()
                .any(|&lane| lane == 0 || lane > self.info.key_count)
            || keep.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err("请至少保留一轨，并至少删除一轨");
        }
        if keep
            .iter()
            .all(|&lane| self.info.note_counts[lane - 1] == 0)
        {
            return Err("保留的轨道没有音符");
        }
        let selection = keep
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join("-");
        let suffix = format!("[{new_count}K {selection}]");
        let mut destinations = vec![None; self.info.key_count];
        for (index, &lane) in keep.iter().enumerate() {
            destinations[lane - 1] = Some((index * 2 + 1) * 256 / new_count);
        }

        let mut notes = self.note_lanes.iter().copied().peekable();
        let mut output = String::with_capacity(self.source.len());
        for (index, raw) in self.source.split_inclusive('\n').enumerate() {
            let ending = if raw.ends_with("\r\n") {
                "\r\n"
            } else if raw.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            if index == self.key_line {
                output.push_str(&format!("CircleSize:{new_count}{ending}"));
            } else if index == self.version_line {
                output.push_str(&format!(
                    "Version:{} {suffix}{ending}",
                    self.info.difficulty
                ));
            } else if Some(index) == self.id_line {
                output.push_str(&format!("BeatmapID:0{ending}"));
            } else if let Some((_, lane)) = notes.next_if(|&(line, _)| line == index) {
                if let Some(x) = destinations[lane] {
                    let (_, tail) = raw.split_once(',').ok_or(INVALID_NOTE)?;
                    output.push_str(&format!("{x},{tail}"));
                }
            } else {
                output.push_str(raw);
            }
        }
        Ok((output, suffix))
    }
}

pub(super) fn read_chart(path: &Path) -> std::io::Result<String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("osu"))
        || !path.is_file()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "请选择一个 .osu 文件",
        ));
    }
    let mut source = String::new();
    File::open(path)?
        .take(MAX_CHART_BYTES + 1)
        .read_to_string(&mut source)?;
    if source.len() as u64 > MAX_CHART_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            ".osu 文件超过 16 MiB",
        ));
    }
    Ok(source)
}

pub(super) fn inspect(source: &str) -> Result<ManiaLaneChart, &'static str> {
    Ok(Chart::parse(source)?.info)
}

pub(super) fn reduce(source: &str, keep: &[usize]) -> Result<(String, String), &'static str> {
    Chart::parse(source)?.reduce(keep)
}

pub(super) fn write_copy(path: &Path, contents: &str, suffix: &str) -> std::io::Result<PathBuf> {
    let name = path.file_stem().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "无法确定谱面文件名")
    })?;
    let mut name = name.to_os_string();
    name.push(format!(" {suffix}.osu"));
    let output = path.with_file_name(name);
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    // Stage beside the source so audio, backgrounds and samples remain resolvable.
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(contents.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(&output).map_err(|err| err.error)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\u{feff}osu file format v14\r\n\r\n[General]\r\nAudioFilename: audio.mp3\r\nMode: 3\r\n[Metadata]\r\nVersion:Insane\r\nBeatmapID:321\r\nBeatmapSetID:123\r\n[Difficulty]\r\nCircleSize:7.0\r\nOverallDifficulty:8\r\n[Events]\r\n0,0,\"bg.jpg\",0,0\r\n[TimingPoints]\r\n0,500,4,2,1,50,1,0\r\n[HitObjects]\r\n0,192,100,1,0,0:0:0:0:\r\n109,192,150,5,0,0:0:0:0:tap.wav\r\n255,192,200,128,8,350:0:0:0:0:\r\n256,192,225,128,0,400:1:2:3:4:hold.wav\r\n512,192,300,1,0,0:0:0:0:\r\n";

    #[test]
    fn remaps_selected_lanes_left_to_right_and_preserves_taps_holds_and_assets() {
        let input = inspect(SAMPLE).unwrap();
        assert_eq!(input.key_count, 7);
        assert_eq!(input.note_counts, vec![1, 1, 0, 2, 0, 0, 1]);
        let (output, suffix) = reduce(SAMPLE, &[2, 3, 4, 7]).unwrap();
        assert_eq!(suffix, "[4K 2-3-4-7]");
        let expected = SAMPLE
            .replace("CircleSize:7.0", "CircleSize:4")
            .replace("Version:Insane", "Version:Insane [4K 2-3-4-7]")
            .replace("BeatmapID:321", "BeatmapID:0")
            .replace("0,192,100,1,0,0:0:0:0:\r\n", "")
            .replace("109,192,150", "64,192,150")
            .replace("255,192,200", "320,192,200")
            .replace("256,192,225", "320,192,225")
            .replace("512,192,300", "448,192,300");
        assert_eq!(output, expected);
        assert_eq!(inspect(&output).unwrap().note_counts, vec![1, 0, 2, 1]);
    }

    #[test]
    fn preserves_no_final_newline_and_supports_the_outer_lanes_of_double_stage_charts() {
        let source = SAMPLE.replace("7.0", "18").replace("\r\n", "\n");
        let (result, _) = reduce(source.trim_end(), &[1, 18]).unwrap();
        assert!(result.ends_with("384,192,300,1,0,0:0:0:0:"));
        assert_eq!(inspect(&result).unwrap().note_counts, vec![1, 1]);
        let no_sample = source.replace("512,192,300,1,0,0:0:0:0:", "512,192,300,1,0");
        assert!(
            reduce(no_sample.trim_end(), &[1, 18])
                .unwrap()
                .0
                .ends_with("384,192,300,1,0")
        );
    }

    #[test]
    fn rejects_unsupported_charts_and_invalid_or_empty_selections() {
        for invalid in [
            SAMPLE.replace("Mode: 3", "Mode: 0"),
            SAMPLE.replace("CircleSize:7.0", "CircleSize:7.5"),
            SAMPLE.replace("CircleSize:7.0", "CircleSize:19"),
            SAMPLE.replace("350:0", "bad:0"),
            SAMPLE.replace("192,100,1,", "192,100,2,"),
        ] {
            assert!(inspect(&invalid).is_err());
        }
        for selection in [
            vec![],
            vec![0],
            vec![8],
            vec![2, 2],
            vec![7, 2],
            vec![3],
            (1..=7).collect(),
        ] {
            assert!(reduce(SAMPLE, &selection).is_err());
        }
    }

    #[test]
    fn exports_beside_the_source_without_overwriting_either_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("谱面.OSU");
        std::fs::write(&path, SAMPLE).unwrap();
        let (chart, suffix) = reduce(&read_chart(&path).unwrap(), &[1, 2, 4, 7]).unwrap();
        let out = write_copy(&path, &chart, &suffix).unwrap();
        assert_eq!(out, dir.path().join("谱面 [4K 1-2-4-7].osu"));
        assert_eq!(
            write_copy(&path, "other", &suffix).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read_to_string(&out).unwrap(), chart);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SAMPLE);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
