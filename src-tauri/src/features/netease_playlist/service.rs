use std::collections::HashMap;
use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;

use crate::error::{CommandError, CommandResult};
use crate::infrastructure::logging::{LogSpan, finish_span, global};

use crate::domain::{MusicPlaylist as NeteasePlaylist, MusicPlaylistTrack as NeteaseTrack};

const PLAYLIST_DETAIL_URL: &str = "https://music.163.com/api/v6/playlist/detail";
const SONG_DETAIL_URL: &str = "https://music.163.com/api/song/detail";
/// 非官方接口，带上站点来源更接近浏览器行为。
const REFERER_URL: &str = "https://music.163.com/";

/// 批量详情接口一次最多取 100 首。
const BATCH_SIZE: usize = 100;
/// 批次间隔。这里主动限速，避免把非官方接口打成风控目标。
const BATCH_INTERVAL: Duration = Duration::from_millis(300);
const MAX_TRACKS: usize = 2000;
const MIN_PLAYLIST_ID_LEN: usize = 4;
const MAX_PLAYLIST_ID_LEN: usize = 20;
const MAX_ALIASES_PER_FIELD: usize = 3;

// ---------------------------------------------------------------------------
// 外部契约：只声明实际读取的字段。
// 字段名保留网易云原样（camelCase 的用 rename_all），转换在下面的函数里完成。
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct PlaylistDetailResponse {
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    playlist: Option<RawPlaylist>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPlaylist {
    #[serde(default)]
    name: String,
    #[serde(default)]
    cover_img_url: Option<String>,
    /// 完整的曲目 ID 列表。`playlist.tracks` 只有前 10 首，不可用于全量。
    #[serde(default)]
    track_ids: Vec<RawTrackId>,
}

#[derive(Debug, Deserialize)]
struct RawTrackId {
    id: u64,
}

#[derive(Debug, Deserialize)]
struct SongBatchResponse {
    #[serde(default)]
    songs: Vec<RawSong>,
}

#[derive(Debug, Deserialize)]
struct RawSong {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    name: String,
    /// 新版字段。
    #[serde(default)]
    ar: Vec<RawArtist>,
    /// 旧版字段，只有部分数据仍在使用。
    #[serde(default)]
    artists: Vec<RawArtist>,
    #[serde(default)]
    al: Option<RawAlbum>,
    #[serde(default)]
    album: Option<RawAlbum>,
    /// 时长（毫秒），新版字段。
    #[serde(default)]
    dt: Option<u64>,
    /// 时长（毫秒），旧版字段。
    #[serde(default)]
    duration: Option<u64>,
    /// 曲目标题别名（新版字段）。
    #[serde(default)]
    alia: Vec<String>,
    /// 曲目标题别名（旧版字段，`api/song/detail` 常返回此名）。
    #[serde(default)]
    alias: Vec<String>,
    /// 曲目译名（新版字段）。
    #[serde(default)]
    tns: Vec<String>,
    /// 曲目译名（旧版字段）。
    #[serde(rename = "transNames", default)]
    trans_names: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawArtist {
    #[serde(default)]
    name: String,
    #[serde(default)]
    alias: Vec<String>,
    #[serde(default)]
    tns: Vec<String>,
    #[serde(default)]
    trans: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawAlbum {
    #[serde(default)]
    name: String,
}

// ---------------------------------------------------------------------------
// 纯转换：不触网、不读文件，可直接单元测试。
// ---------------------------------------------------------------------------

/// 校验歌单 ID 形态。只接受纯数字，避免把任意输入拼进 URL。
pub(crate) fn validate_playlist_id(playlist_id: &str) -> CommandResult<String> {
    let value = playlist_id.trim();
    if !value.is_empty()
        && value.len() >= MIN_PLAYLIST_ID_LEN
        && value.len() <= MAX_PLAYLIST_ID_LEN
        && value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Ok(value.to_string());
    }
    Err(CommandError::new(
        "NETEASE_INVALID_PLAYLIST_ID",
        "歌单 ID 必须是 4 到 20 位数字",
    ))
}

/// 判定是否为网易云常见的“动画/游戏/影视剧主题曲”纯备注文本，而非真实曲名别名。
fn is_media_note_alias(value: &str) -> bool {
    if !(value.contains('《') && value.contains('》')) {
        return false;
    }
    const NOTE_MARKERS: [&str; 12] = [
        "片头曲",
        "片尾曲",
        "主题曲",
        "插曲",
        "印象曲",
        "角色歌",
        "宣传曲",
        "推广曲",
        "OP",
        "ED",
        "BGM",
        "OST",
    ];
    let upper = value.to_uppercase();
    NOTE_MARKERS
        .iter()
        .any(|marker| value.contains(marker) || upper.contains(marker))
}

/// 清洗并去重别名列表：剔除空白、纯数字、纯标点、纯影视备注及与主名称重复的项。
fn sanitize_aliases<'a, I>(primaries: &[&str], raw: I, limit: usize) -> Vec<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut seen: Vec<String> = primaries
        .iter()
        .map(|item| item.trim().to_lowercase())
        .filter(|item| !item.is_empty())
        .collect();
    let mut result = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() || is_media_note_alias(trimmed) {
            continue;
        }
        // 纯数字或纯标点不含检索信息，跳过。
        if !trimmed.chars().any(char::is_alphanumeric)
            || trimmed
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch.is_whitespace())
        {
            continue;
        }
        let lowered = trimmed.to_lowercase();
        if seen.iter().any(|existing| existing == &lowered) {
            continue;
        }
        seen.push(lowered);
        result.push(trimmed.to_string());
        if result.len() >= limit {
            break;
        }
    }
    result
}

/// 读取曲目的歌手数组（新旧字段兼容）。
fn song_artists(song: &RawSong) -> &[RawArtist] {
    if song.ar.is_empty() {
        &song.artists
    } else {
        &song.ar
    }
}

/// 多歌手以 `" / "` 连接，与前端 `splitArtists` 的拆分规则对齐。
fn artists_of(song: &RawSong) -> String {
    song_artists(song)
        .iter()
        .map(|artist| artist.name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 单曲外部结构 → 内部结构。新旧字段同时兼容。
fn track_from_song(song: &RawSong) -> NeteaseTrack {
    // 新版用 al，旧版用 album；只读一份会在部分数据上得到空专辑名。
    let album_name = song
        .al
        .as_ref()
        .map(|album| album.name.as_str())
        .or_else(|| song.album.as_ref().map(|album| album.name.as_str()))
        .map(str::trim)
        .unwrap_or_default();
    let title = song.name.trim().to_string();
    let title_aliases = sanitize_aliases(
        &[title.as_str()],
        song.alia
            .iter()
            .chain(song.alias.iter())
            .chain(song.tns.iter())
            .chain(song.trans_names.iter())
            .map(String::as_str),
        MAX_ALIASES_PER_FIELD,
    );
    let artists = song_artists(song);
    let primary_artists: Vec<&str> = artists.iter().map(|artist| artist.name.as_str()).collect();
    let artist_aliases = sanitize_aliases(
        &primary_artists,
        artists.iter().flat_map(|artist| {
            artist
                .alias
                .iter()
                .chain(artist.tns.iter())
                .map(String::as_str)
                .chain(artist.trans.as_deref())
        }),
        MAX_ALIASES_PER_FIELD,
    );
    NeteaseTrack {
        song_id: song.id,
        title,
        artist: artists_of(song),
        album: album_name.to_string(),
        duration_ms: song.dt.or(song.duration).unwrap_or(0),
        title_aliases,
        artist_aliases,
    }
}

/// 按 `trackIds` 的顺序重组曲目，并统计拿不到详情的数量。
///
/// 批量详情接口**不保证**返回顺序与请求一致，也不保证每首都有结果
/// （下架、无版权、地区受限都可能缺失）。所以必须显式按 ID 顺序回填，
/// 缺失的计数上报而不是静默丢弃。
fn assemble_tracks(track_ids: &[u64], songs: &[RawSong]) -> (Vec<NeteaseTrack>, usize) {
    let by_id: HashMap<u64, NeteaseTrack> = songs
        .iter()
        .filter(|song| song.id != 0)
        .map(|song| (song.id, track_from_song(song)))
        .collect();

    // 用 get 而不是 remove：同一首歌在歌单里可能出现多次，顺序也要保留。
    let tracks: Vec<NeteaseTrack> = track_ids
        .iter()
        .filter_map(|id| by_id.get(id).cloned())
        .collect();
    let unavailable = track_ids.len().saturating_sub(tracks.len());
    (tracks, unavailable)
}

// ---------------------------------------------------------------------------
// 网络编排
// ---------------------------------------------------------------------------

fn http_client() -> CommandResult<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!(
            "OPP/",
            env!("CARGO_PKG_VERSION"),
            " (netease playlist import)"
        ))
        .default_headers({
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(
                reqwest::header::REFERER,
                reqwest::header::HeaderValue::from_static(REFERER_URL),
            );
            headers
        })
        .build()
        .map_err(|error| CommandError::network(error.to_string()))
}

fn status_error(label: &str, status: StatusCode) -> CommandError {
    if status == StatusCode::TOO_MANY_REQUESTS {
        return CommandError::new("NETEASE_RATE_LIMITED", "网易云接口请求过于频繁，请稍后再试");
    }
    if matches!(
        status,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ) {
        return CommandError::new(
            "NETEASE_PLAYLIST_UNAVAILABLE",
            "网易云歌单不可访问，可能是私密歌单、需要登录或已删除。请使用公开歌单链接。",
        );
    }
    CommandError::new("NETEASE_SERVER_ERROR", format!("{label}返回 HTTP {status}"))
}

/// `ids=[1,2,3]` 的方括号必须编码，否则会被中间层截断。
fn song_detail_url(ids: &[u64]) -> String {
    let joined = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("ids", &format!("[{joined}]"))
        .finish();
    format!("{SONG_DETAIL_URL}?{query}")
}

pub async fn fetch_playlist(playlist_id: &str) -> CommandResult<NeteasePlaylist> {
    let span = global().map(|logger| logger.operation("netease_playlist", "fetch_playlist"));
    let result = fetch_playlist_inner(playlist_id, span.as_ref()).await;
    finish_span(span, result)
}

async fn fetch_playlist_inner(
    playlist_id: &str,
    span: Option<&LogSpan>,
) -> CommandResult<NeteasePlaylist> {
    let playlist_id = validate_playlist_id(playlist_id)?;
    let client = http_client()?;

    let detail_query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("id", &playlist_id)
        .finish();
    let response = client
        .get(format!("{PLAYLIST_DETAIL_URL}?{detail_query}"))
        .send()
        .await;
    if let Some(span) = span {
        span.http_request(
            "GET",
            PLAYLIST_DETAIL_URL,
            response
                .as_ref()
                .ok()
                .map(|response| response.status().as_u16()),
        );
    }
    let response =
        response.map_err(|error| CommandError::network(format!("网易云歌单请求失败：{error}")))?;
    if !response.status().is_success() {
        return Err(status_error("网易云歌单", response.status()));
    }
    let detail: PlaylistDetailResponse = response
        .json()
        .await
        .map_err(|error| CommandError::network(format!("网易云歌单响应解析失败：{error}")))?;

    // 接口在歌单不存在时通常返回非 200 的 code，但 HTTP 状态仍是 200。
    if let Some(code) = detail.code.filter(|code| *code != 200) {
        return Err(CommandError::new(
            "NETEASE_PLAYLIST_UNAVAILABLE",
            format!("歌单不可访问（code {code}），可能已删除或需要登录"),
        ));
    }
    let playlist = detail.playlist.ok_or_else(|| {
        CommandError::new("NETEASE_PLAYLIST_NOT_FOUND", "歌单不存在，或该歌单未公开")
    })?;

    let track_ids = playlist
        .track_ids
        .iter()
        .map(|track| track.id)
        .filter(|id| *id != 0)
        .collect::<Vec<_>>();
    if track_ids.is_empty() {
        return Err(CommandError::new(
            "NETEASE_PLAYLIST_EMPTY",
            "该歌单没有曲目",
        ));
    }
    if track_ids.len() > MAX_TRACKS {
        return Err(CommandError::new(
            "NETEASE_PLAYLIST_TOO_LARGE",
            format!(
                "歌单曲目过多（{} 首），暂支持 {} 首以内",
                track_ids.len(),
                MAX_TRACKS
            ),
        ));
    }

    let mut songs = Vec::with_capacity(track_ids.len());
    for (index, batch) in track_ids.chunks(BATCH_SIZE).enumerate() {
        if index > 0 {
            tokio::time::sleep(BATCH_INTERVAL).await;
        }
        let response = client.get(song_detail_url(batch)).send().await;
        if let Some(span) = span {
            span.http_request(
                "GET",
                SONG_DETAIL_URL,
                response
                    .as_ref()
                    .ok()
                    .map(|response| response.status().as_u16()),
            );
        }
        let response = response
            .map_err(|error| CommandError::network(format!("网易云曲目请求失败：{error}")))?;
        if !response.status().is_success() {
            return Err(status_error("网易云曲目", response.status()));
        }
        let payload: SongBatchResponse = response
            .json()
            .await
            .map_err(|error| CommandError::network(format!("网易云曲目响应解析失败：{error}")))?;
        songs.extend(payload.songs);
    }

    let (tracks, unavailable_count) = assemble_tracks(&track_ids, &songs);
    if tracks.is_empty() {
        return Err(CommandError::new(
            "NETEASE_PLAYLIST_EMPTY",
            "该歌单的曲目全部不可用",
        ));
    }

    let name = if playlist.name.trim().is_empty() {
        format!("网易云歌单 {playlist_id}")
    } else {
        playlist.name.trim().to_string()
    };

    Ok(NeteasePlaylist {
        playlist_id,
        name,
        cover_url: playlist.cover_img_url,
        total: track_ids.len(),
        unavailable_count,
        tracks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse_songs(value: serde_json::Value) -> Vec<RawSong> {
        serde_json::from_value::<SongBatchResponse>(value)
            .expect("测试数据应当可以反序列化")
            .songs
    }

    #[test]
    fn accepts_digit_only_playlist_ids() {
        assert_eq!(validate_playlist_id(" 8671635818 ").unwrap(), "8671635818");
        assert!(validate_playlist_id("abc").is_err());
        assert!(validate_playlist_id("12").is_err());
        assert!(validate_playlist_id("1 OR 1=1").is_err());
        assert!(validate_playlist_id("").is_err());
    }

    #[test]
    fn reads_new_style_fields() {
        let songs = parse_songs(json!({
            "songs": [{
                "id": 1499588333u64,
                "name": "ΩΩPARTS",
                "ar": [{ "name": "かめりあ" }],
                "al": { "name": "ΩΩPARTS" },
                "dt": 411670u64
            }]
        }));
        let track = track_from_song(&songs[0]);
        assert_eq!(track.title, "ΩΩPARTS");
        assert_eq!(track.artist, "かめりあ");
        assert_eq!(track.album, "ΩΩPARTS");
        assert_eq!(track.duration_ms, 411670);
    }

    #[test]
    fn falls_back_to_legacy_fields() {
        // 旧数据只有 artists / album / duration，读新版字段会得到空值。
        let songs = parse_songs(json!({
            "songs": [{
                "id": 7u64,
                "name": "Legacy Song",
                "artists": [{ "name": "Old Artist" }],
                "album": { "name": "Old Album" },
                "duration": 123456u64
            }]
        }));
        let track = track_from_song(&songs[0]);
        assert_eq!(track.artist, "Old Artist");
        assert_eq!(track.album, "Old Album");
        assert_eq!(track.duration_ms, 123456);
    }

    #[test]
    fn joins_multiple_artists_with_slash() {
        let songs = parse_songs(json!({
            "songs": [{
                "id": 1u64,
                "name": "Purple Palace",
                "ar": [{ "name": "BilliumMoto" }, { "name": "Silentroom" }]
            }]
        }));
        // 前端 splitArtists 按 " / " 拆分，这里的连接符不能改。
        assert_eq!(
            track_from_song(&songs[0]).artist,
            "BilliumMoto / Silentroom"
        );
    }

    #[test]
    fn reorders_by_track_ids_and_counts_unavailable() {
        let songs = parse_songs(json!({
            "songs": [
                { "id": 3u64, "name": "Third", "ar": [{ "name": "A" }] },
                { "id": 1u64, "name": "First", "ar": [{ "name": "A" }] }
            ]
        }));
        // 歌单顺序是 1,2,3，其中 2 拿不到详情（下架）。
        let (tracks, unavailable) = assemble_tracks(&[1, 2, 3], &songs);
        assert_eq!(
            tracks
                .iter()
                .map(|track| track.title.as_str())
                .collect::<Vec<_>>(),
            vec!["First", "Third"]
        );
        assert_eq!(unavailable, 1);
    }

    #[test]
    fn keeps_duplicate_playlist_entries() {
        let songs = parse_songs(json!({
            "songs": [{ "id": 5u64, "name": "Twice", "ar": [{ "name": "A" }] }]
        }));
        let (tracks, unavailable) = assemble_tracks(&[5, 5], &songs);
        assert_eq!(tracks.len(), 2);
        assert_eq!(unavailable, 0);
    }

    #[test]
    fn reads_camel_case_playlist_fields() {
        let detail = serde_json::from_value::<PlaylistDetailResponse>(json!({
            "code": 200,
            "playlist": {
                "name": "OSU! World Cup 定制Tiebreaker",
                "coverImgUrl": "https://p1.music.126.net/cover.jpg",
                "trackIds": [{ "id": 11u64 }, { "id": 22u64 }]
            }
        }))
        .expect("歌单详情应当可以反序列化");
        let playlist = detail.playlist.unwrap();
        assert_eq!(playlist.name, "OSU! World Cup 定制Tiebreaker");
        assert_eq!(
            playlist.cover_img_url.as_deref(),
            Some("https://p1.music.126.net/cover.jpg")
        );
        assert_eq!(
            playlist
                .track_ids
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            vec![11, 22]
        );
    }

    #[test]
    fn encodes_brackets_in_the_batch_url() {
        let url = song_detail_url(&[1499588333, 1849838203]);
        // 方括号必须编码成 %5B / %5D，否则会被网关截断。
        assert!(url.contains("%5B1499588333"));
        assert!(url.contains("%5D"));
    }

    #[test]
    fn parses_and_sanitizes_title_and_artist_aliases() {
        let songs = parse_songs(json!({
            "songs": [{
                "id": 2026u64,
                "name": "紅蓮華",
                "alia": ["动画《鬼灭之刃》片头曲", "Gurenge", "紅蓮華", "12345", "   "],
                "tns": ["红莲华", "gurenge"],
                "ar": [{
                    "name": "LiSA",
                    "alias": ["織部里沙", "lisa", "Oribe Risa"],
                    "trans": "里沙"
                }]
            }]
        }));
        let track = track_from_song(&songs[0]);
        assert_eq!(track.title_aliases, vec!["Gurenge", "红莲华"]);
        assert_eq!(track.artist_aliases, vec!["織部里沙", "Oribe Risa", "里沙"]);
    }

    #[test]
    fn reads_legacy_alias_and_trans_names_fields() {
        let songs = parse_songs(json!({
            "songs": [{
                "id": 2027u64,
                "name": "最終舞曲",
                "alias": ["Final Waltz"],
                "transNames": ["最终舞曲"],
                "artists": [{
                    "name": "かめりあ",
                    "alias": ["Camellia"]
                }]
            }]
        }));
        let track = track_from_song(&songs[0]);
        assert_eq!(track.title_aliases, vec!["Final Waltz", "最终舞曲"]);
        assert_eq!(track.artist_aliases, vec!["Camellia"]);
    }
}
