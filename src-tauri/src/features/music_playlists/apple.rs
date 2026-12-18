use reqwest::{Client, Url, redirect::Policy};
use serde_json::Value;

use crate::domain::{MusicPlaylist, MusicPlaylistTrack};
use crate::error::{CommandError, CommandResult};
use crate::infrastructure::logging::LogSpan;

use super::{http, links};

const LABEL: &str = "Apple Music";
const ENDPOINT: &str = "https://music.apple.com";
// 较长的共享歌单在公开页面只返回前 300 首，且没有续页。
const WEB_PREVIEW_LIMIT: usize = 300;

fn allows_redirect(url: &Url, playlist_id: &str) -> bool {
    url.scheme() == "https"
        && links::trusted_web_url(url)
        && url.host_str() == Some(links::APPLE_HOST)
        && links::apple_id(url).is_some_and(|(_, id)| id == playlist_id)
}

pub(super) async fn fetch(
    storefront: String,
    id: String,
    span: Option<&LogSpan>,
) -> CommandResult<MusicPlaylist> {
    let expected_id = id.clone();
    let client = http::client(Policy::custom(move |attempt| {
        if attempt.previous().len() < 4 && allows_redirect(attempt.url(), &expected_id) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    }))?;
    let result = read_page(&client, &storefront, &id, span).await;
    // 海外分享链接在中国区有时会重定向到首页，按同一歌单 ID 尝试中国区页面。
    if storefront != "cn"
        && result
            .as_ref()
            .is_err_and(|error| error.code == "PLAYLIST_UNAVAILABLE")
    {
        return read_page(&client, "cn", &id, span).await;
    }
    result
}

async fn read_page(
    client: &Client,
    storefront: &str,
    id: &str,
    span: Option<&LogSpan>,
) -> CommandResult<MusicPlaylist> {
    let url = format!("{ENDPOINT}/{storefront}/playlist/{id}");
    let response = http::send(client.get(url), LABEL, ENDPOINT, span).await?;
    if response.status().is_redirection() {
        return Err(http::unavailable(LABEL));
    }
    http::check_status(LABEL, response.status())?;
    let body = http::body(response, LABEL).await?;
    let html = std::str::from_utf8(&body).map_err(|_| http::invalid_response(LABEL))?;
    decode_page(html, id)
}

fn decode_page(html: &str, id: &str) -> CommandResult<MusicPlaylist> {
    let payload = html
        .split("<script")
        .skip(1)
        .find_map(|script| {
            let (attributes, body) = script.split_once('>')?;
            attributes
                .split_ascii_whitespace()
                .any(|attr| {
                    matches!(
                        attr,
                        "id=\"serialized-server-data\"" | "id='serialized-server-data'"
                    )
                })
                .then(|| body.split_once("</script>").map(|(json, _)| json))
                .flatten()
        })
        .ok_or_else(|| http::invalid_response(LABEL))?;
    let payload: Value =
        serde_json::from_str(payload).map_err(|_| http::invalid_response(LABEL))?;
    let pages = payload["data"]
        .as_array()
        .ok_or_else(|| http::invalid_response(LABEL))?;
    let page = pages
        .iter()
        .find(|page| {
            page["intent"]["$kind"] == "PlaylistDetailPageIntent"
                && page["intent"]["contentDescriptor"]["identifiers"]["storeAdamID"] == id
        })
        .ok_or_else(|| http::unavailable(LABEL))?;
    let sections = page["data"]["sections"]
        .as_array()
        .ok_or_else(|| http::invalid_response(LABEL))?;
    let header = sections
        .iter()
        .find(|section| section["itemKind"] == "containerDetailHeaderLockup")
        .map(|section| &section["items"][0])
        .ok_or_else(|| http::invalid_response(LABEL))?;
    let name = header["title"]
        .as_str()
        .ok_or_else(|| http::invalid_response(LABEL))?;
    let total = header["trackCount"]
        .as_u64()
        .ok_or_else(|| http::invalid_response(LABEL))?;
    if total >= WEB_PREVIEW_LIMIT as u64 {
        return Err(CommandError::new(
            "PLAYLIST_TOO_LARGE",
            "Apple Music 公开网页最多显示 300 首曲目，无法确认歌单是否完整。请拆成少于 300 首的歌单后导入。",
        ));
    }
    let total = total as usize;
    let mut tracks = Vec::with_capacity(total);
    let mut visible = 0;
    for section in sections
        .iter()
        .filter(|section| section["itemKind"] == "trackLockup")
    {
        let items = section["items"]
            .as_array()
            .ok_or_else(|| http::invalid_response(LABEL))?;
        visible += items.len();
        tracks.extend(items.iter().filter_map(parse_track));
    }
    if visible != total {
        return Err(CommandError::new(
            "PLAYLIST_INCOMPLETE",
            "Apple Music 公开网页没有返回完整歌单。请确认链接的地区和公开状态，或粘贴曲目列表。",
        ));
    }
    Ok(MusicPlaylist {
        playlist_id: id.to_owned(),
        name: name.to_owned(),
        cover_url: None,
        total,
        unavailable_count: total - tracks.len(),
        tracks,
    })
}

fn parse_track(item: &Value) -> Option<MusicPlaylistTrack> {
    let title = item["title"].as_str()?.trim();
    if title.is_empty() || item["isDisabled"] == true {
        return None;
    }
    let artist = item["subtitleLinks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|link| link["title"].as_str())
        .collect::<Vec<_>>()
        .join(" / ");
    let song_id = item["contentDescriptor"]["identifiers"]["storeAdamID"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .unwrap_or_default();
    Some(MusicPlaylistTrack {
        song_id,
        title: title.to_owned(),
        artist: if artist.is_empty() {
            item["artistName"].as_str().unwrap_or_default().to_owned()
        } else {
            artist
        },
        album: String::new(),
        duration_ms: item["duration"].as_u64().unwrap_or_default(),
        title_aliases: Vec::new(),
        artist_aliases: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_public_tracks_and_preserves_unavailable_count() {
        let html = r#"<script type="application/json" id="serialized-server-data">
          {"data":[{"intent":{"$kind":"PlaylistDetailPageIntent","contentDescriptor":{"identifiers":{"storeAdamID":"pl.u-public"}}},
          "data":{"sections":[
            {"itemKind":"containerDetailHeaderLockup","items":[{"title":"A playlist","trackCount":2}]},
            {"itemKind":"trackLockup","items":[{"title":"Track","duration":192000,"subtitleLinks":[{"title":"One"},{"title":"Two"}]}, {"title":"Missing","isDisabled":true}]}
          ]}}]}</script>"#;
        let playlist = decode_page(html, "pl.u-public").unwrap();
        assert_eq!(playlist.name, "A playlist");
        assert_eq!(playlist.total, 2);
        assert_eq!(playlist.unavailable_count, 1);
        assert_eq!(playlist.tracks[0].artist, "One / Two");
        assert_eq!(playlist.tracks[0].duration_ms, 192_000);
        let partial = html.replace("\"trackCount\":2", "\"trackCount\":3");
        assert_eq!(
            decode_page(&partial, "pl.u-public").unwrap_err().code,
            "PLAYLIST_INCOMPLETE"
        );
        let preview = html.replace("\"trackCount\":2", "\"trackCount\":300");
        assert_eq!(
            decode_page(&preview, "pl.u-public").unwrap_err().code,
            "PLAYLIST_TOO_LARGE"
        );
    }
}
