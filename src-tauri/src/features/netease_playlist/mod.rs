//! 网易云歌单拉取。负责取回曲目列表，匹配与落库由前端与 collections 承担。
//! 服务实现位于 opp-core，本目录只保留 Tauri 命令层。
mod commands;

pub use commands::fetch_netease_playlist;
pub(crate) use opp_core::features::netease_playlist::*;
