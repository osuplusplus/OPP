//! OpenTabletDriver（OTD）数位板驱动的检测、托管启停与配置备份。
//! 服务实现位于 opp-core，本目录只保留 Tauri 命令层。
pub mod commands;

pub(crate) use opp_core::features::tablet_driver::*;
