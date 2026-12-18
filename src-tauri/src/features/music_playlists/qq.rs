use reqwest::{Url, header::REFERER, redirect::Policy};
use serde::Deserialize;

use crate::domain::{MusicPlaylist, MusicPlaylistTrack};
use crate::error::{CommandError, CommandResult};
use crate::infrastructure::logging::LogSpan;

use super::http;

const LABEL: &str = "QQ 音乐";
const ENDPOINT: &str = "https://c.y.qq.com/qzone/fcg-bin/fcg_ucc_getcdinfo_byids_cp.fcg";
const MAX_TRACKS: usize = 2000;
const PAGE_SIZE: usize = 200;

#[derive(Deserialize)]
struct PlaylistResponse {
    code: i32,
    #[serde(default)]
    cdlist: Vec<PlaylistPage>,
}

#[derive(Deserialize)]
struct PlaylistPage {
    disstid: String,
    dir_show: u8,
    dissname: String,
    logo: Option<String>,
    total_song_num: usize,
    song_begin: usize,
    songlist: Vec<Song>,
}

#[derive(Deserialize)]
struct Song {
    #[serde(default)]
    songid: u64,
    #[serde(default)]
    songname: String,
    #[serde(default)]
    songorig: String,
    #[serde(default)]
    albumname: String,
    #[serde(default)]
    interval: u64,
    #[serde(default)]
    singer: Vec<Singer>,
}

#[derive(Deserialize)]
struct Singer {
    name: String,
}

impl Song {
    fn into_track(self) -> Option<MusicPlaylistTrack> {
        let title = self.songname.trim();
        let original = self.songorig.trim();
        if title.is_empty() {
            return None;
        }
        let artist = self
            .singer
            .iter()
            .map(|singer| singer.name.trim())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(" / ");
        let title_aliases = if !original.is_empty() && original != title {
            vec![original.to_owned()]
        } else {
            Vec::new()
        };
        Some(MusicPlaylistTrack {
            song_id: self.songid,
            title: title.to_owned(),
            artist,
            album: self.albumname,
            duration_ms: self.interval.saturating_mul(1000),
            title_aliases,
            artist_aliases: Vec::new(),
        })
    }
}

fn decode_page(bytes: &[u8], id: &str, offset: usize) -> CommandResult<PlaylistPage> {
    let mut response: PlaylistResponse =
        serde_json::from_slice(bytes).map_err(|_| http::invalid_response(LABEL))?;
    match response.code {
        -1 | 10 => return Err(http::unavailable(LABEL)),
        0 => {}
        code => {
            return Err(CommandError::new(
                "PLAYLIST_SERVER_ERROR",
                format!("QQ 音乐返回错误 {code}，请稍后重试"),
            ));
        }
    }
    let page = response
        .cdlist
        .pop()
        .ok_or_else(|| http::unavailable(LABEL))?;
    if page.dir_show == 0 {
        return Err(http::unavailable(LABEL));
    }
    if page.disstid != id
        || page.song_begin != offset
        || page.songlist.len() > page.total_song_num.saturating_sub(offset)
        || (page.songlist.is_empty() && offset < page.total_song_num)
    {
        return Err(http::invalid_response(LABEL));
    }
    Ok(page)
}

pub(super) async fn fetch(id: String, span: Option<&LogSpan>) -> CommandResult<MusicPlaylist> {
    let client = http::client(Policy::none())?;
    let mut url = Url::parse(ENDPOINT).expect("valid QQ Music endpoint");
    url.query_pairs_mut().extend_pairs([
        ("type", "1"),
        ("json", "1"),
        ("utf8", "1"),
        ("onlysong", "0"),
        ("format", "json"),
        ("outCharset", "utf-8"),
        ("disstid", id.as_str()),
        ("song_num", &PAGE_SIZE.to_string()),
    ]);
    let read_page = |offset: usize| {
        let mut url = url.clone();
        url.query_pairs_mut()
            .append_pair("song_begin", &offset.to_string());
        let request = client.get(url).header(REFERER, "https://y.qq.com/");
        let id = &id;
        async move {
            let response = http::send(request, LABEL, ENDPOINT, span).await?;
            http::check_status(LABEL, response.status())?;
            decode_page(&http::body(response, LABEL).await?, id, offset)
        }
    };
    let first = read_page(0).await?;
    let total = first.total_song_num;
    if total > MAX_TRACKS {
        return Err(CommandError::new(
            "PLAYLIST_TOO_LARGE",
            format!("QQ 音乐歌单共有 {total} 首歌曲，请分成每份最多 {MAX_TRACKS} 首的歌单后导入"),
        ));
    }
    let mut songs = first.songlist;
    while songs.len() < total {
        let next = read_page(songs.len()).await?;
        if next.total_song_num != total {
            return Err(CommandError::new(
                "PLAYLIST_CHANGED",
                "读取时 QQ 音乐歌单的曲目总数发生变化，请重新导入",
            ));
        }
        songs.extend(next.songlist);
    }
    let tracks: Vec<_> = songs.into_iter().filter_map(Song::into_track).collect();
    Ok(MusicPlaylist {
        name: first.dissname,
        cover_url: first.logo,
        total,
        unavailable_count: total.saturating_sub(tracks.len()),
        tracks,
        playlist_id: id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_an_ordered_page_with_seconds_and_multiple_artists() {
        let response = br#"{"code":0,"cdlist":[{"disstid":"3805603854","dir_show":1,
            "dissname":"Public","total_song_num":223,"song_begin":200,"songlist":[
            {"songid":1,"songname":"Title","songorig":"Original","albumname":"Album","interval":240,
             "singer":[{"name":"First"},{"name":"Second"}]},
            {"songid":2,"songname":"Next"}
        ]}]}"#;
        let page = decode_page(response, "3805603854", 200).unwrap();
        let mut tracks = page.songlist.into_iter().filter_map(Song::into_track);
        let first = tracks.next().unwrap();
        assert_eq!(first.artist, "First / Second");
        assert_eq!(first.duration_ms, 240_000);
        assert_eq!(first.title_aliases, ["Original"]);
        assert_eq!(tracks.next().unwrap().title, "Next");
        assert_eq!(
            decode_page(response, "3805603854", 0).err().unwrap().code,
            "PLAYLIST_INVALID_RESPONSE"
        );
    }

    #[test]
    fn private_and_missing_lists_do_not_start_matching() {
        for response in [br#"{"code":10}"#.as_slice(), br#"{"code":-1}"#] {
            assert_eq!(
                decode_page(response, "9704400387", 0).err().unwrap().code,
                "PLAYLIST_UNAVAILABLE"
            );
        }
    }
}
