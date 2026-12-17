//! OPP 后端应用入口：组装 Tauri、共享状态、后台监视器与命令注册。

mod commands;
mod features;
mod infrastructure;
mod shell;
mod state;
mod tools;

pub(crate) use opp_core::{domain, error};
pub(crate) use opp_core::{log_error, log_info, log_warn};

use commands::*;
mod startup;
use infrastructure::portable_update;
use state::AppState;
use tauri::Manager;

/// 便携版更新助手入口：进程以更新助手参数启动时仅执行文件替换并返回 `true`，
/// 调用方应直接返回，不再初始化窗口、托盘与插件进入正常应用流程。
pub fn run_portable_update_helper_if_requested() -> bool {
    portable_update::run_helper_if_requested()
}

/// 应用主入口：注册插件与命令、初始化日志与共享状态、拉起后台监视器与托盘；
/// 退出事件中按顺序释放本地数据库、音乐运行时、tosu 与日志资源。
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 须在任何子进程（opener 插件、danser、tosu、ffmpeg）派生前剥离 AppImage
    // 泄漏给子进程的加载器变量，否则 OAuth 打开浏览器等操作可能崩溃（issue #51）。
    infrastructure::platform::strip_appimage_loader_env();
    tauri::Builder::default()
        // opp:// 深链的待确认赛事链接队列，需在深链插件初始化之前完成托管。
        .manage(features::tournament_pools::uri::TournamentLinks::default())
        // 单实例守卫：二次启动时唤起已激活窗口；`opp:` 深链参数交由深链插件处理。
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            // Deep-link forwarding has already run. Its handler restores the main window.
            if !argv.iter().any(|arg| arg.starts_with("opp:"))
                && app.try_state::<AppState>().is_some()
            {
                features::music_player::windows::show_active(app);
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(startup::setup)
        .invoke_handler(commands::handler!())
        .build(tauri::generate_context!())
        .expect("failed to build OPP")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                startup::shutdown(app);
            }
        });
}
