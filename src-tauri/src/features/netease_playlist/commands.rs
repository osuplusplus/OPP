use crate::{domain::MusicPlaylist, error::CommandResult};

use super::service;

#[tauri::command]
/// 拉取指定网易云歌单的全部曲目。
///
/// 只做参数透传与错误转换，业务逻辑在 `service::fetch_playlist` 中，
/// 便于脱离 Tauri 单独测试。
pub async fn fetch_netease_playlist(playlist_id: String) -> CommandResult<MusicPlaylist> {
    service::fetch_playlist(&playlist_id).await
}
