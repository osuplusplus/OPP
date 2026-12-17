//! 主窗口创建后的唯一 setup 编排。前端并行入口见 src/app/startup.ts，流程见 docs/启动流程.md。
use crate::state::AppState;
use crate::{features, infrastructure};
use features::{game_session::start_game_monitor, obs::start_obs_monitor};
use infrastructure::logging;
use infrastructure::portable_update;
use tauri::{
    Manager,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

/// Linux 专属：把主窗口收缩到显示器工作区的 90% 以内并重新居中，
/// 规避 X11 窗口管理器把超工作区的无边框窗口强制最大化。
#[cfg(target_os = "linux")]
fn fit_linux_main_window(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    let Some(monitor) = window.current_monitor()?.or(window.primary_monitor()?) else {
        return Ok(());
    };
    let scale = monitor.scale_factor();
    let work_area = monitor.work_area();
    let logical = work_area.size.to_logical::<f64>(scale);

    // X11 窗口管理器常会把大于工作区的无边框窗口直接最大化。
    // 默认 1440×900 在 1366×768 或小数缩放后的 1080p 工作区中会
    // 触发该行为，因此按工作区保留 10% 边距，同时保留原默认上限。
    let width = 1440.0_f64.min((logical.width * 0.9).floor()).max(1.0);
    let height = 900.0_f64.min((logical.height * 0.9).floor()).max(1.0);
    window.set_min_size(Some(tauri::LogicalSize::new(
        1120.0_f64.min(width),
        720.0_f64.min(height),
    )))?;
    window.set_fullscreen(false)?;
    window.unmaximize()?;
    window.set_size(tauri::LogicalSize::new(width, height))?;

    let physical_width = (width * scale).round() as i32;
    let physical_height = (height * scale).round() as i32;
    let x = work_area.position.x + (work_area.size.width as i32 - physical_width) / 2;
    let y = work_area.position.y + (work_area.size.height as i32 - physical_height) / 2;
    window.set_position(tauri::PhysicalPosition::new(x, y))?;
    Ok(())
}

/// 把 opp-core 事件总线上的事件转发给 Tauri 窗口与 Rust 监听器。
fn forward_events(app: tauri::AppHandle) {
    use tauri::Emitter;
    let mut events = opp_core::events::subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match events.recv().await {
                Ok(envelope) => {
                    let delivered = match envelope.target.as_deref() {
                        Some(target) => {
                            app.emit_to(target, envelope.name.as_str(), &envelope.payload)
                        }
                        None => app.emit(envelope.name.as_str(), &envelope.payload),
                    };
                    if let Err(error) = delivered {
                        crate::log_warn!(
                            "app.events",
                            "事件 {} 转发失败：{}",
                            envelope.name,
                            error
                        );
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    crate::log_warn!("app.events", "事件转发落后，已跳过 {skipped} 条");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

pub(crate) fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    opp_core::runtime::install(tauri::async_runtime::handle().inner().clone());
    forward_events(app.handle().clone());
    install_services(app)?;
    start_library(app.handle().clone());
    start_monitors(app);
    configure_window_and_tray(app)?;
    portable_update::schedule_stale_cleanup();
    Ok(())
}

fn install_services(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let app_data_dir = app.path().app_data_dir()?;
    let logger = logging::init(&app_data_dir);
    logger.log(
        "INFO",
        "app.lifecycle",
        format!("OPP {} started", env!("CARGO_PKG_VERSION")),
    );
    app.manage(AppState::new(&app_data_dir)?);
    app.manage(logger);
    #[cfg(windows)]
    infrastructure::desktop_shortcut::initialize(app.handle(), &app_data_dir);
    features::tournament_pools::uri::initialize(app.handle());
    let state = app.state::<AppState>();
    // Windows：创建隐藏宿主窗口承接系统媒体集成；失败时降级为
    // 应用内播放控制，不阻断启动。
    #[cfg(windows)]
    let media_hwnd = {
        let host = tauri::WindowBuilder::new(app, "music-media-host")
            .title("OPP music media host")
            .visible(false)
            .skip_taskbar(true)
            .build()
            .and_then(|host| host.hwnd().map(|hwnd| hwnd.0 as usize));
        match host {
            Ok(hwnd) => Some(hwnd),
            Err(error) => {
                crate::log_warn!(
                    "music_player",
                    "无法创建系统媒体宿主，保留窗口播放控制：{}",
                    error
                );
                None
            }
        }
    };
    #[cfg(not(windows))]
    let media_hwnd = None;
    state.music.start(app.handle().clone(), media_hwnd);

    Ok(())
}

/// 先订阅，恢复结束前只合并事件，不触发扫描。监听线程创建失败时独立重试。
fn start_library(app: tauri::AppHandle) {
    let local_analysis = app.state::<AppState>().local_analysis.clone();
    let watching = local_analysis.clone();
    tauri::async_runtime::spawn(async move {
        while !watching.is_stopping() && !watching.start_watchers() {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
    tauri::async_runtime::spawn(async move {
        let cache_loader = local_analysis.clone();
        if let Err(error) = infrastructure::tasks::background("load_cached_indexes", move || {
            cache_loader.load_cached_indexes()
        })
        .await
        {
            local_analysis.restore_failed(error);
        }
        if local_analysis.restored() && !local_analysis.is_stopping() {
            app.state::<AppState>()
                .music
                .initialize_queue(local_analysis)
                .await;
        }
    });
}

fn start_monitors(app: &tauri::App) {
    let state = app.state::<AppState>();
    start_game_monitor(
        state.local_analysis.clone(),
        state.game_monitor.clone(),
        app.handle().clone(),
    );
    start_obs_monitor(app.handle().clone());
    features::overlay::service::initialize(app.handle());
}

fn configure_window_and_tray(app: &tauri::App) -> tauri::Result<()> {
    let icon = tauri::image::Image::from_bytes(include_bytes!("../../public/01.png"))?;
    if let Some(window) = app.get_webview_window("main") {
        #[cfg(target_os = "linux")]
        if let Err(error) = fit_linux_main_window(&window) {
            crate::log_warn!("app.lifecycle", "无法按 Linux 工作区调整主窗口：{}", error);
        }
        window.set_icon(icon.clone())?;
    }
    let show_window = MenuItem::with_id(app, "show-window", "显示界面", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "exit", "退出", true, None::<&str>)?;
    let tray_menu = Menu::with_items(app, &[&show_window, &exit])?;
    TrayIconBuilder::with_id("opp-tray")
        .icon(icon)
        .tooltip("OPP")
        .menu(&tray_menu)
        .on_menu_event(|tray, event| match event.id().as_ref() {
            "show-window" => {
                features::music_player::windows::show_active(tray.app_handle());
            }
            "exit" => tray.app_handle().exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                features::music_player::windows::show_active(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

pub(crate) fn shutdown(app: &tauri::AppHandle) {
    app.state::<AppState>().local_analysis.shutdown();
    app.state::<AppState>().local_database.shutdown();
    app.state::<AppState>().music.shutdown();
    features::tosu::cleanup_on_exit(&app.state::<AppState>().tosu);
    logging::shutdown();
}
