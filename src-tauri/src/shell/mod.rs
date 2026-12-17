//! 桌面壳专属的 Tauri 命令。

pub(crate) mod logging_commands;
pub(crate) mod platform_commands;

pub(crate) fn window_error(error: tauri::Error) -> opp_core::CommandError {
    opp_core::CommandError::from_error("WINDOW_OPERATION_ERROR", error)
}
