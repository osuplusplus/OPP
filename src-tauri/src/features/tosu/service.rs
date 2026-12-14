//! tosu 进程生命周期管理与 v2 实时 WebSocket 连接的建立、重连。
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
};

use chrono::Utc;
use futures_util::StreamExt;
use tauri::{AppHandle, Emitter};
use tokio_tungstenite::connect_async;
use url::Url;

use crate::{
    domain::AppSettings,
    error::{CommandError, CommandResult},
    infrastructure::logging,
};

use super::models::{TosuLiveSnapshot, TosuLogEntry};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

// Windows 子进程启动标志：不弹出控制台窗口。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

// 内存环形缓冲保留的日志条数上限，超出即丢弃最旧日志。
const MAX_LOG_LINES: usize = 500;

/// tosu 集成的共享运行时状态：托管子进程、日志缓冲与实时连接。
pub struct TosuRuntime {
    /// OPP 托管启动的 tosu 子进程；外部启动的实例不在此处。
    tosu_process: Mutex<Option<Child>>,
    /// OPP 托管启动的 tosu-lyrics 代理子进程。
    lyrics_process: Mutex<Option<Child>>,
    logs: Mutex<VecDeque<TosuLogEntry>>,
    /// 最近一次实时快照，供覆盖层等只读消费方读取。
    live: Mutex<Option<TosuLiveSnapshot>>,
    /// 实时连接任务存活标志，防止重复拉起重连任务。
    connecting: std::sync::atomic::AtomicBool,
    last_error: Mutex<Option<String>>,
    /// 实时连接期望的 API 基地址。设置变更后由 `ensure_live_connection` 更新，
    /// 断线重连时读取最新值，避免旧任务拿着过期地址无限重试。
    live_base: Mutex<Option<String>>,
}

impl Default for TosuRuntime {
    fn default() -> Self {
        Self {
            tosu_process: Mutex::new(None),
            lyrics_process: Mutex::new(None),
            logs: Mutex::new(VecDeque::new()),
            live: Mutex::new(None),
            connecting: std::sync::atomic::AtomicBool::new(false),
            last_error: Mutex::new(None),
            live_base: Mutex::new(None),
        }
    }
}

/// 规范化 API 基地址：仅接受带主机的 HTTP(S)，剥离路径、查询、片段与末尾斜杠。
pub fn normalize_base_url(input: &str) -> CommandResult<String> {
    let mut url = Url::parse(input.trim())
        .map_err(|_| CommandError::new("INVALID_TOSU_API_URL", "tosu API 地址无效"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(CommandError::new(
            "INVALID_TOSU_API_URL",
            "tosu API 地址必须是 HTTP(S) 基地址",
        ));
    }
    url.set_path("");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string().trim_end_matches('/').to_owned())
}

/// 从设置解析 tosu 可执行文件并校验；未配置时报 `TOSU_NOT_CONFIGURED`。
#[cfg(windows)]
pub fn executable_path(settings: &AppSettings) -> CommandResult<PathBuf> {
    let raw = settings.tosu_executable_path.as_deref().ok_or_else(|| {
        CommandError::new("TOSU_NOT_CONFIGURED", "请先在工具 > tosu 中选择 tosu.exe")
    })?;
    validate_executable(Path::new(raw))
}

/// 从设置解析 tosu-lyrics 代理可执行文件；平台回退策略见下方注释。
pub fn lyrics_executable_path(settings: &AppSettings) -> CommandResult<PathBuf> {
    // 与 tosu 一致：Linux 优先使用 PATH 中的 tosu-proxy，回退用户配置；Windows
    // 仅使用用户配置。
    #[cfg(not(windows))]
    if let Some(found) = crate::infrastructure::platform::find_in_path("tosu-proxy") {
        return Ok(found);
    }
    let raw = settings
        .tosu_lyrics_executable_path
        .as_deref()
        .ok_or_else(|| {
            CommandError::new(
                "TOSU_LYRICS_NOT_CONFIGURED",
                "请先选择 tosu-proxy 可执行文件",
            )
        })?;
    validate_lyrics_executable(Path::new(raw))
}

/// 校验路径是官方发行包命名（Windows `tosu.exe` / 其他平台 `tosu`）的文件，
/// 返回规范化后的绝对路径。
pub fn validate_executable(path: &Path) -> CommandResult<PathBuf> {
    // 仅接受存在的可执行文件；后续启动使用规范化路径避免配置中的相对路径漂移。
    let path = path.canonicalize().map_err(|_| {
        CommandError::new("TOSU_EXECUTABLE_NOT_FOUND", "未找到所选的 tosu 可执行文件")
    })?;
    let valid_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            #[cfg(windows)]
            {
                name.eq_ignore_ascii_case("tosu.exe")
            }
            #[cfg(not(windows))]
            {
                name.eq_ignore_ascii_case("tosu")
            }
        });
    if !path.is_file() || !valid_name {
        return Err(CommandError::new(
            "INVALID_TOSU_EXECUTABLE",
            "请选择官方发行包中的 tosu 可执行文件",
        ));
    }
    Ok(path)
}

/// 校验 tosu-lyrics 代理可执行文件（`tosu-proxy`），返回规范化后的绝对路径。
pub fn validate_lyrics_executable(path: &Path) -> CommandResult<PathBuf> {
    let path = path.canonicalize().map_err(|_| {
        CommandError::new(
            "TOSU_LYRICS_EXECUTABLE_NOT_FOUND",
            "未找到所选的 tosu-lyrics 代理可执行文件",
        )
    })?;
    let valid_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            #[cfg(windows)]
            {
                name.eq_ignore_ascii_case("tosu-proxy.exe")
            }
            #[cfg(not(windows))]
            {
                name.eq_ignore_ascii_case("tosu-proxy")
            }
        });
    if !path.is_file() || !valid_name {
        return Err(CommandError::new(
            "INVALID_TOSU_LYRICS_EXECUTABLE",
            "请选择 tosu-lyrics 发行包中的 tosu-proxy 可执行文件",
        ));
    }
    Ok(path)
}

/// 记录一条日志：按内容与来源粗分级别，写入全局日志、环形缓冲并广播前端事件。
fn record(runtime: &TosuRuntime, app: &AppHandle, stream: &str, message: impl Into<String>) {
    let message = message.into();
    let lower = message.to_ascii_lowercase();
    let level = if lower.contains("error") || lower.contains("failed") || lower.contains("panic") {
        "error"
    } else if stream.contains("stderr") || lower.contains("warn") {
        "warning"
    } else {
        "info"
    };
    let entry = TosuLogEntry {
        at: Utc::now(),
        stream: stream.into(),
        level: level.into(),
        message,
    };
    if let Some(logger) = logging::global() {
        logger.log(
            &level.to_ascii_uppercase(),
            &format!("tosu.{}", stream.replace(':', ".")),
            &entry.message,
        );
    }
    if let Ok(mut logs) = runtime.logs.lock() {
        logs.push_back(entry.clone());
        if logs.len() > MAX_LOG_LINES {
            logs.pop_front();
        }
    }
    let _ = app.emit("tosu-log", entry);
}

/// 记录 system 来源的日志（OPP 自身产生的事件，而非子进程输出）。
pub fn log_system(runtime: &TosuRuntime, app: &AppHandle, message: impl Into<String>) {
    record(runtime, app, "system", message);
}

/// 解码一行子进程输出：先按 UTF-8，失败后自动检测编码（如 Windows 的 GBK）。
fn decode_log_line(bytes: &[u8]) -> String {
    let bytes = bytes
        .strip_suffix(b"\n")
        .unwrap_or(bytes)
        .strip_suffix(b"\r")
        .unwrap_or(bytes);
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let encoding = detector.guess(None, true);
    let (text, _, _) = encoding.decode(bytes);
    text.into_owned()
}

/// 起后台线程逐行读取子进程输出并记录，避免管道缓冲区写满阻塞子进程。
fn read_output<R: std::io::Read + Send + 'static>(
    reader: R,
    stream: &'static str,
    runtime: Arc<TosuRuntime>,
    app: AppHandle,
) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match reader.read_until(b'\n', &mut bytes) {
                Ok(0) => break,
                Ok(_) => {
                    let line = decode_log_line(&bytes);
                    if !line.trim().is_empty() {
                        record(&runtime, &app, stream, line);
                    }
                }
                Err(error) => {
                    record(
                        &runtime,
                        &app,
                        "system",
                        format!("读取 tosu {stream} 日志失败：{error}"),
                    );
                    break;
                }
            }
        }
    });
}

pub fn is_owned_running(runtime: &TosuRuntime) -> bool {
    is_process_running(&runtime.tosu_process)
}

pub fn is_lyrics_owned_running(runtime: &TosuRuntime) -> bool {
    is_process_running(&runtime.lyrics_process)
}

/// 探测托管的子进程是否存活：能收集到退出状态即视为已结束。
fn is_process_running(process: &Mutex<Option<Child>>) -> bool {
    process
        .lock()
        .ok()
        .and_then(|mut child| {
            child
                .as_mut()
                .and_then(|child| child.try_wait().ok().flatten())
                .map(|_| false)
                .or_else(|| child.as_ref().map(|_| true))
        })
        .unwrap_or(false)
}

/// 检测系统中是否有任意 tosu 实例在运行（含用户自行启动的），探测方式按平台分支。
pub fn process_running() -> bool {
    #[cfg(windows)]
    {
        crate::infrastructure::platform::named_process_running("tosu.exe", "tosu")
    }
    #[cfg(not(windows))]
    {
        !crate::infrastructure::platform::tosu_process_ids().is_empty()
    }
}

/// 检测 tosu-proxy 歌词代理进程是否在运行（含外部启动的实例）。
pub fn lyrics_process_running() -> bool {
    crate::infrastructure::platform::named_process_running("tosu-proxy.exe", "tosu-proxy")
}

// 代码作为固定参数传入，标准输入只传递管道关闭信号，不解释其中的数据。
#[cfg(any(not(windows), test))]
const ELEVATED_TOSU_WATCHDOG_SCRIPT: &str = include_str!("watchdog.py");

#[cfg(any(not(windows), test))]
const SYSTEM_TOSU_PATHS: [&str; 3] = ["/usr/bin/tosu", "/usr/local/bin/tosu", "/opt/tosu/tosu"];

#[cfg(not(windows))]
pub(super) fn managed_tosu_path() -> CommandResult<&'static Path> {
    let executable = SYSTEM_TOSU_PATHS
        .into_iter()
        .map(Path::new)
        .find(|path| path.exists())
        .ok_or_else(|| CommandError::new(
            "TOSU_NOT_IN_PATH",
            "托管启动仅支持系统安装的 /usr/bin/tosu、/usr/local/bin/tosu 或 /opt/tosu/tosu。其他版本请自行启动后连接。",
        ))?;
    crate::infrastructure::platform::validate_trusted_program(executable)?;
    Ok(executable)
}

#[cfg(not(windows))]
fn spawn_elevated_tosu(runtime: &Arc<TosuRuntime>, app: &AppHandle) -> CommandResult<()> {
    use crate::infrastructure::platform::{tosu_watchdog_python, validate_trusted_program};

    let mut guard = runtime
        .tosu_process
        .lock()
        .map_err(|_| CommandError::new("TOSU_PROCESS_LOCKED", "tosu 进程状态不可用"))?;
    if let Some(child) = guard.as_mut()
        && child.try_wait()?.is_none()
    {
        return Ok(());
    }
    let executable = managed_tosu_path()?;
    let pkexec = Path::new("/usr/bin/pkexec");
    if !pkexec.exists() {
        return Err(CommandError::new(
            "PKEXEC_NOT_FOUND",
            "请安装 PolicyKit（/usr/bin/pkexec）。",
        ));
    }
    validate_trusted_program(pkexec)?;
    let python = tosu_watchdog_python()?;
    let child = Command::new(pkexec)
        .arg("--disable-internal-agent")
        .arg(python)
        .args(["-I", "-S", "-c", ELEVATED_TOSU_WATCHDOG_SCRIPT])
        .arg(executable)
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            CommandError::new(
                "TOSU_START_FAILED",
                format!("无法通过 pkexec 启动 tosu：{error}"),
            )
        })?;
    let id = child.id();
    *guard = Some(child);
    drop(guard);
    let watch_runtime = runtime.clone();
    let watch_app = app.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let Ok(mut guard) = watch_runtime.tosu_process.lock() else {
                return;
            };
            let Some(child) = guard.as_mut().filter(|child| child.id() == id) else {
                return;
            };
            match child.try_wait() {
                Ok(None) => continue,
                Ok(Some(status)) if status.success() => {
                    guard.take();
                }
                _ => {
                    guard.take();
                    drop(guard);
                    record(
                        &watch_runtime,
                        &watch_app,
                        "system",
                        "托管 tosu 已退出。请检查 PolicyKit 授权、系统 Python 3、程序权限及 /proc/self/fd，也可自行启动后连接。",
                    );
                }
            }
            return;
        }
    });
    record(
        runtime,
        app,
        "system",
        "已请求 PolicyKit 授权。停止托管或退出 OPP 时将自动终止本次启动的 tosu。",
    );
    Ok(())
}

/// 按设置随 tosu 启动歌词代理：已有外部代理则仅提示，未配置则静默跳过。
fn start_lyrics_if_configured(runtime: Arc<TosuRuntime>, settings: &AppSettings, app: AppHandle) {
    if !settings.launch_tosu_lyrics_with_tosu || is_lyrics_owned_running(&runtime) {
        return;
    }
    if lyrics_process_running() {
        record(
            &runtime,
            &app,
            "lyrics:system",
            "检测到外部启动的 tosu-lyrics 代理。",
        );
        return;
    }
    let executable = match lyrics_executable_path(settings) {
        Ok(path) => path,
        Err(_) => {
            record(
                &runtime,
                &app,
                "lyrics:system",
                "tosu-lyrics 未配置，已跳过歌词代理启动。",
            );
            return;
        }
    };
    // 找到就跟着 tosu 直接以普通子进程启动，不额外管理生命周期/权限。
    let mut command = Command::new(&executable);
    command
        .current_dir(executable.parent().unwrap_or(Path::new(".")))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    match command.spawn() {
        Ok(mut child) => {
            if let Some(stdout) = child.stdout.take() {
                read_output(stdout, "lyrics:stdout", runtime.clone(), app.clone());
            }
            if let Some(stderr) = child.stderr.take() {
                read_output(stderr, "lyrics:stderr", runtime.clone(), app.clone());
            }
            if let Ok(mut process) = runtime.lyrics_process.lock() {
                *process = Some(child);
            }
            record(
                &runtime,
                &app,
                "lyrics:system",
                "tosu-lyrics 代理已由 OPP 在后台启动。访问 http://127.0.0.1:41280/lyrics/",
            );
        }
        Err(error) => record(
            &runtime,
            &app,
            "lyrics:system",
            format!("无法启动 tosu-lyrics 代理：{error}"),
        ),
    }
}

/// 启动 tosu：已有任意实例在运行则直接连接其 API；否则按平台拉起托管进程
/// （Linux 经 pkexec 提权），最后确保实时 WebSocket 连接建立。
pub fn start(
    runtime: Arc<TosuRuntime>,
    settings: &AppSettings,
    app: AppHandle,
) -> CommandResult<()> {
    if is_owned_running(&runtime) {
        return Ok(());
    }
    if process_running() {
        record(
            &runtime,
            &app,
            "system",
            "检测到外部启动的 tosu，OPP 将直接连接其 API。",
        );
        start_lyrics_if_configured(runtime.clone(), settings, app.clone());
        ensure_live_connection(runtime, settings.tosu_api_base_url.clone(), app);
        return Ok(());
    }
    // Linux 提权只允许固定系统安装，不读取用户 PATH 或写入提权程序配置。
    #[cfg(not(windows))]
    {
        spawn_elevated_tosu(&runtime, &app)?;
        start_lyrics_if_configured(runtime.clone(), settings, app.clone());
        ensure_live_connection(runtime, settings.tosu_api_base_url.clone(), app);
        return Ok(());
    }
    #[cfg(windows)]
    {
        let executable = executable_path(settings)?;
        // OPP 托管启动的 tosu 不自动打开浏览器 dashboard（覆盖层等后台场景
        // 不应弹出窗口）；只增改目标键，保留用户其余 tosu.env 配置。
        crate::features::overlay::ingame::patch_tosu_env(
            executable.parent().unwrap_or(Path::new(".")),
            "OPEN_DASHBOARD_ON_STARTUP",
            "false",
        )?;
        let mut command = Command::new(&executable);
        command
            .current_dir(executable.parent().unwrap_or(Path::new(".")))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.creation_flags(CREATE_NO_WINDOW);
        let mut child = command.spawn().map_err(|error| {
            CommandError::new("TOSU_START_FAILED", format!("无法启动 tosu：{error}"))
        })?;
        if let Some(stdout) = child.stdout.take() {
            read_output(stdout, "stdout", runtime.clone(), app.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            read_output(stderr, "stderr", runtime.clone(), app.clone());
        }
        *runtime
            .tosu_process
            .lock()
            .map_err(|_| CommandError::new("TOSU_PROCESS_LOCKED", "tosu 进程状态不可用"))? =
            Some(child);
        record(&runtime, &app, "system", "tosu 已由 OPP 在后台启动。");
        start_lyrics_if_configured(runtime.clone(), settings, app.clone());
        ensure_live_connection(runtime, settings.tosu_api_base_url.clone(), app);
        Ok(())
    }
}

/// 停止由 OPP 启动的 tosu-lyrics 代理（普通子进程，直接 kill）
fn stop_owned_lyrics(runtime: &TosuRuntime, app: &AppHandle) {
    if let Ok(mut lyrics) = runtime.lyrics_process.lock()
        && let Some(mut child) = lyrics.take()
    {
        let _ = child.kill();
        let _ = child.wait();
        record(
            runtime,
            app,
            "lyrics:system",
            "已停止由 OPP 启动的 tosu-lyrics 代理。",
        );
    }
}

/// OPP 退出时关闭 Linux 看门狗管道并终止托管的歌词代理。
pub fn cleanup_on_exit(runtime: &TosuRuntime) {
    #[cfg(not(windows))]
    if let Ok(mut guard) = runtime.tosu_process.lock()
        && let Some(child) = guard.as_mut()
    {
        drop(child.stdin.take());
    }
    if let Ok(mut lyrics) = runtime.lyrics_process.lock()
        && let Some(mut child) = lyrics.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// 只停止 OPP 自己启动的实例。Linux 关闭看门狗管道，不按名称或 PID 提权杀进程。
pub fn stop(runtime: &TosuRuntime, app: &AppHandle) -> CommandResult<()> {
    let mut guard = runtime
        .tosu_process
        .lock()
        .map_err(|_| CommandError::new("TOSU_PROCESS_LOCKED", "tosu 进程状态不可用"))?;
    let child = guard.take();
    drop(guard);
    #[cfg(not(windows))]
    stop_owned_lyrics(runtime, app);
    let Some(mut child) = child else {
        return Err(CommandError::new(
            "TOSU_NOT_OWNED",
            "OPP 只能停止由自身启动的 tosu，外部实例请在启动处停止。",
        ));
    };
    #[cfg(not(windows))]
    {
        drop(child.stdin.take());
        // 授权窗口仍可能在等待用户操作，不能在此同步 wait。
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        record(runtime, app, "system", "已请求停止托管的 tosu。");
    }
    #[cfg(windows)]
    {
        let _ = child.kill();
        let _ = child.wait();
        stop_owned_lyrics(runtime, app);
        record(runtime, app, "system", "已停止由 OPP 启动的 tosu。");
    }
    Ok(())
}

pub fn logs(runtime: &TosuRuntime) -> Vec<TosuLogEntry> {
    runtime
        .logs
        .lock()
        .map(|logs| logs.iter().cloned().collect())
        .unwrap_or_default()
}

pub fn last_error(runtime: &TosuRuntime) -> Option<String> {
    runtime
        .last_error
        .lock()
        .ok()
        .and_then(|error| error.clone())
}

/// 最近一次实时快照（覆盖层 HTTP 状态服务等只读消费方使用）。
pub fn live_snapshot(runtime: &TosuRuntime) -> Option<TosuLiveSnapshot> {
    runtime.live.lock().ok().and_then(|live| live.clone())
}

/// 把 HTTP(S) 基地址换算成 tosu v2 WebSocket 端点。
fn websocket_endpoint(base: &str) -> CommandResult<String> {
    let mut url = Url::parse(base)
        .map_err(|_| CommandError::new("INVALID_TOSU_API_URL", "tosu API 地址无效"))?;
    url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
        .map_err(|_| CommandError::new("INVALID_TOSU_API_URL", "tosu API 地址无效"))?;
    url.set_path("/websocket/v2");
    Ok(url.to_string())
}

/// 确保实时连接任务在运行（全局单实例）；内部循环负责断线重连，地址在每次
/// 重连前从 `live_base` 读取最新值，设置变更后无需重建任务。
pub fn ensure_live_connection(runtime: Arc<TosuRuntime>, base: String, app: AppHandle) {
    use std::sync::atomic::Ordering;
    if let Ok(mut live_base) = runtime.live_base.lock() {
        *live_base = Some(base);
    }
    if runtime.connecting.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        // 连接任务存续期间保持 connecting=true（防外部探测重复拉起任务）；
        // 用 Drop guard 复位，任务 panic 时也能恢复可重连状态。
        struct ConnectingGuard(Arc<TosuRuntime>);
        impl Drop for ConnectingGuard {
            fn drop(&mut self) {
                self.0.connecting.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ConnectingGuard(runtime.clone());
        // 断线自动重连：覆盖层等常驻消费者依赖持续数据流，tosu 重启后
        // 无需人工干预。指数退避封顶 30s，成功后复位。
        let mut backoff = std::time::Duration::from_secs(2);
        let mut fail_streak = 0u32;
        loop {
            let base = runtime
                .live_base
                .lock()
                .ok()
                .and_then(|base| base.clone())
                .unwrap_or_default();
            let endpoint = match websocket_endpoint(&base) {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    *runtime
                        .last_error
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error.message);
                    if fail_streak == 0 {
                        record(&runtime, &app, "system", "tosu API 地址无效，等待重试。");
                    }
                    fail_streak += 1;
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(30));
                    continue;
                }
            };
            match connect_async(&endpoint).await {
                Ok((mut stream, _)) => {
                    *runtime
                        .last_error
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                    if fail_streak == 0 {
                        record(&runtime, &app, "system", "已连接到 tosu v2 实时 API。");
                    } else {
                        record(&runtime, &app, "system", "已重新连接到 tosu v2 实时 API。");
                    }
                    fail_streak = 0;
                    backoff = std::time::Duration::from_secs(2);
                    while let Some(message) = stream.next().await {
                        match message {
                            Ok(message) if message.is_text() => {
                                match serde_json::from_str::<serde_json::Value>(
                                    message.to_text().unwrap_or_default(),
                                ) {
                                    Ok(value) => {
                                        let snapshot = TosuLiveSnapshot::from_v2(&value);
                                        if let Ok(mut current) = runtime.live.lock() {
                                            *current = Some(snapshot.clone());
                                        }
                                        let _ = app.emit("tosu-live-data", snapshot);
                                    }
                                    Err(error) => record(
                                        &runtime,
                                        &app,
                                        "system",
                                        format!("无法解析 tosu 实时数据：{error}"),
                                    ),
                                }
                            }
                            Ok(_) => {}
                            Err(error) => {
                                *runtime
                                    .last_error
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                    Some(error.to_string());
                                if fail_streak == 0 {
                                    record(
                                        &runtime,
                                        &app,
                                        "system",
                                        format!("tosu 实时连接已断开：{error}，将自动重连。"),
                                    );
                                }
                                fail_streak += 1;
                                break;
                            }
                        }
                    }
                    if fail_streak == 0 {
                        // 读取循环自然结束 = 连接被对端关闭（如 tosu 退出）。
                        record(
                            &runtime,
                            &app,
                            "system",
                            "tosu 实时连接已关闭，将自动重连。",
                        );
                        fail_streak += 1;
                    }
                }
                Err(error) => {
                    *runtime
                        .last_error
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error.to_string());
                    if fail_streak == 0 {
                        record(
                            &runtime,
                            &app,
                            "system",
                            format!("无法连接 tosu API：{error}，将自动重连。"),
                        );
                    }
                    fail_streak += 1;
                }
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(30));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalizes_api_urls() {
        assert_eq!(
            normalize_base_url("http://127.0.0.1:24050/").unwrap(),
            "http://127.0.0.1:24050"
        );
    }
    #[test]
    fn rejects_non_http_urls() {
        assert!(normalize_base_url("ws://127.0.0.1:24050").is_err());
    }

    #[test]
    fn builds_websocket_endpoint_from_base() {
        assert_eq!(
            websocket_endpoint("http://127.0.0.1:24050").unwrap(),
            "ws://127.0.0.1:24050/websocket/v2"
        );
        assert_eq!(
            websocket_endpoint("https://tosu.example.com").unwrap(),
            "wss://tosu.example.com/websocket/v2"
        );
        assert!(websocket_endpoint("not a url").is_err());
    }

    #[test]
    fn decodes_non_utf8_windows_log_output() {
        let (bytes, _, _) = encoding_rs::GBK.encode("歌词代理已启动");
        assert_eq!(decode_log_line(&bytes), "歌词代理已启动");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn watchdog_rejects_untrusted_locations_and_stops_only_its_child() {
        let result = Command::new("/usr/bin/python3")
            .args([
                "-I",
                "-S",
                "-c",
                include_str!("watchdog_test.py"),
                ELEVATED_TOSU_WATCHDOG_SCRIPT,
            ])
            .status()
            .unwrap();
        assert!(result.success());
    }

    #[test]
    fn watchdog_accepts_only_system_install_locations() {
        for path in SYSTEM_TOSU_PATHS {
            assert!(ELEVATED_TOSU_WATCHDOG_SCRIPT.contains(path));
        }
        assert!(!ELEVATED_TOSU_WATCHDOG_SCRIPT.contains("unlink("));
        assert!(!ELEVATED_TOSU_WATCHDOG_SCRIPT.contains("os.kill("));
    }
}
