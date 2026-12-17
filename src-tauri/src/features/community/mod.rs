//! 社区功能：赛事浏览与房间的创建/管理，
//! 经 `CommunityClient` 复用 BeatmapHub 的认证与传输。
//! 服务实现位于 opp-core，本目录只保留 Tauri 命令层。
mod commands;

pub use commands::*;
pub(crate) use opp_core::features::community::*;
