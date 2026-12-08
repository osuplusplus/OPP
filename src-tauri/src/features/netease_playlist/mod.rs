//! 网易云歌单拉取。负责取回曲目列表，匹配与落库由前端与 collections 承担。

mod commands;
mod models;
mod service;

pub use commands::fetch_netease_playlist;
pub use models::NeteasePlaylist;
