//! 日志目录查询与前端日志接收：日志器由 opp-core 的全局句柄提供。

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use crate::error::{CommandError, CommandResult};
use opp_core::infrastructure::logging::{self, LogFileInfo};

/// 返回日志目录的绝对路径。
#[tauri::command]
pub fn get_log_directory() -> String {
    logging::global()
        .map(|logger| logger.directory().to_string_lossy().into_owned())
        .unwrap_or_default()
}
/// 列出全部日志文件的元信息。
#[tauri::command]
pub fn list_log_files() -> Vec<LogFileInfo> {
    logging::global()
        .map(|logger| logging::list(logger.directory()))
        .unwrap_or_default()
}
/// 用系统默认程序打开日志目录。
#[tauri::command]
pub fn open_log_directory(app: AppHandle) -> CommandResult<()> {
    let directory = logging::global()
        .map(|logger| logger.directory().to_path_buf())
        .ok_or_else(|| CommandError::new("LOG_UNAVAILABLE", "日志尚未初始化"))?;
    app.opener()
        .open_path(directory.to_string_lossy(), None::<&str>)
        .map_err(|e| CommandError::from_error("LOG_OPEN_FAILED", e))
}
/// 打开指定日志文件；先校验名字不含路径分量、扩展名合法且确实存在，防止路径穿越。
#[tauri::command]
pub fn open_log_file(app: AppHandle, name: String) -> CommandResult<()> {
    let directory = logging::global()
        .map(|logger| logger.directory().to_path_buf())
        .ok_or_else(|| CommandError::new("LOG_UNAVAILABLE", "日志尚未初始化"))?;
    let path = directory.join(&name);
    if std::path::Path::new(&name)
        .file_name()
        .and_then(|n| n.to_str())
        != Some(name.as_str())
        || !matches!(
            path.extension().and_then(|x| x.to_str()),
            Some("jsonl" | "txt")
        )
        || !path.is_file()
    {
        return Err(CommandError::new("INVALID_LOG_FILE", "日志文件无效"));
    }
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| CommandError::from_error("LOG_OPEN_FAILED", e))
}
/// 接收前端日志，经统一脱敏管道落盘。
#[tauri::command]
pub fn write_client_log(level: String, target: String, message: String) -> CommandResult<()> {
    if let Some(logger) = logging::global() {
        logger.log(&level, &target, message);
    }
    Ok(())
}
