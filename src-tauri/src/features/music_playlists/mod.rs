//! 读取公开歌单的曲目元数据，交给前端匹配 osu! 谱面。

mod apple;
mod http;
mod links;
mod qq;

use std::time::Duration;

use crate::domain::MusicPlaylist;
use crate::error::{CommandError, CommandResult};
use crate::infrastructure::logging::{finish_span, global};

use links::PlaylistSource;

#[tauri::command]
pub async fn fetch_music_playlist(link: String) -> CommandResult<MusicPlaylist> {
    let span = global().map(|logger| logger.operation("music_playlists", "fetch_music_playlist"));
    let result = fetch_playlist(&link, span.as_ref()).await;
    finish_span(span, result)
}

async fn fetch_playlist(
    link: &str,
    span: Option<&crate::infrastructure::logging::LogSpan>,
) -> CommandResult<MusicPlaylist> {
    let mut source = links::parse(link)?;
    if let PlaylistSource::Short(platform, url) = source {
        source = tokio::time::timeout(Duration::from_secs(20), links::expand(platform, url, span))
            .await
            .map_err(|_| http::timeout(platform.label()))??;
    }
    match source {
        PlaylistSource::Netease(id) => crate::features::netease_playlist::fetch_playlist(&id).await,
        PlaylistSource::Qq(id) => {
            tokio::time::timeout(Duration::from_secs(35), qq::fetch(id, span))
                .await
                .map_err(|_| http::timeout("QQ 音乐"))?
        }
        PlaylistSource::Apple { storefront, id } => {
            tokio::time::timeout(Duration::from_secs(35), apple::fetch(storefront, id, span))
                .await
                .map_err(|_| http::timeout("Apple Music"))?
        }
        PlaylistSource::Short(..) => Err(CommandError::new(
            "PLAYLIST_SHARE_UNRESOLVED",
            "无法展开该歌单分享链接，请复制浏览器地址栏中的完整歌单链接",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requests public playlists whose contents can change"]
    async fn reads_live_public_playlists() {
        for (url, id) in [
            ("https://music.163.com/playlist?id=8671635818", "8671635818"),
            ("https://163cn.tv/zoIxm3", "8725919816"),
            ("https://y.qq.com/n/ryqq/playlist/3805603854", "3805603854"),
            (
                "https://c6.y.qq.com/base/fcgi-bin/u?__=sd2eNDjTg9Zm",
                "7217790312",
            ),
            (
                "https://music.apple.com/cn/playlist/pl.a48daba2d8b047dba9d5b9e756500d67",
                "pl.a48daba2d8b047dba9d5b9e756500d67",
            ),
            (
                "https://music.apple.com/us/playlist/babys-first-miku/pl.u-2aoq8ZzHGl3AYpy",
                "pl.u-2aoq8ZzHGl3AYpy",
            ),
        ] {
            let playlist = fetch_playlist(url, None)
                .await
                .unwrap_or_else(|e| panic!("{url}: {e}"));
            assert_eq!(playlist.playlist_id, id);
            assert!(!playlist.tracks.is_empty());
            assert!(
                playlist
                    .tracks
                    .iter()
                    .any(|track| !track.artist.is_empty() && track.duration_ms > 0)
            );
            assert_eq!(
                playlist.total,
                playlist.tracks.len() + playlist.unavailable_count
            );
            println!(
                "{url}: {} of {} tracks",
                playlist.tracks.len(),
                playlist.total
            );
        }
    }
}
