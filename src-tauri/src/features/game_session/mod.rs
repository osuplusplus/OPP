//! 游戏会话模块：客户端进程监视（Windows 走进程列表、Linux 走 `/proc` 平台
//! 探测）、游戏启动、回放/截图媒体读取，以及游玩期间新回放的差分检测。
mod commands;
mod models;
pub use commands::*;
mod replay_files;
pub use replay_files::choose_game_replay_files;
pub(crate) use replay_files::read_replay as validate_replay_file;

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

// Windows 进程创建标志（0x08000000 = CREATE_NO_WINDOW）：PowerShell 查询与
// 游戏启动共用，避免弹出多余控制台窗口。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::Utc;
use tauri::{AppHandle, Manager, State};

use crate::{
    domain::Ruleset,
    error::{CommandError, CommandResult},
    features::{
        account::ensure_access_token, local_analysis::LocalClient,
        tablet_driver::commands::start_managed_otd, tosu::start_managed_tosu,
    },
    state::AppState,
};

use models::{
    BeatmapOpenResult, GameClientStatus, GameMediaItem, GameReplayPayload, GameScreenshotPayload,
    GameSessionSummary, GameStatusSnapshot, NewReplayItem, NewReplaysDetected, ReplayFingerprint,
    ReplayMapInfo, ReplayWatchSession, UserSnapshot,
};
pub use models::{GameMonitorRuntime, GameSessionRuntime};

/// 读取 osu! 统计字段并转为 `u64`（同一字段 API 可能以整数或浮点返回）。
fn number(value: &serde_json::Value, key: &str) -> Option<u64> {
    value
        .get(key)
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|n| n as u64)))
}

/// 读取 osu! 统计字段并转为 `f64`（同样容忍整数形式的返回）。
fn decimal(value: &serde_json::Value, key: &str) -> Option<f64> {
    value
        .get(key)
        .and_then(|v| v.as_f64().or_else(|| v.as_u64().map(|n| n as f64)))
}

/// 拉取当前登录用户的资料与统计数据快照，会话起点与终点各取一次。
async fn snapshot(state: &AppState, ruleset: Ruleset) -> CommandResult<UserSnapshot> {
    // 游戏会话开始时固定用户资料快照，后续写入媒体元数据不依赖易变的网络状态。
    let token = ensure_access_token(state).await?;
    let profile = state.api.get_own_profile(&token, ruleset).await?;
    let stats = profile
        .statistics
        .as_ref()
        .unwrap_or(&serde_json::Value::Null);
    Ok(UserSnapshot {
        captured_at: Utc::now(),
        username: profile.username,
        pp: decimal(stats, "pp"),
        ranked_score: number(stats, "ranked_score"),
        hit_accuracy: decimal(stats, "hit_accuracy"),
        total_hits: number(stats, "total_hits"),
        total_score: number(stats, "total_score"),
    })
}

/// 通过 PowerShell 列出所有 osu! 进程的可执行文件路径，供路径比对使用。
#[cfg(windows)]
fn running_executables() -> Vec<PathBuf> {
    Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-Process -Name 'osu!' -ErrorAction SilentlyContinue | ForEach-Object { $_.Path }",
        ])
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// 可执行文件路径相等判断；Windows 文件系统大小写不敏感，故忽略大小写。
fn same_executable(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

#[cfg(windows)]
fn executable_running(executable: &Path, running: &[PathBuf]) -> bool {
    running.iter().any(|path| same_executable(path, executable))
}

/// 判断客户端当前是否正在运行。Windows 按可执行文件路径比对进程列表；Linux
/// 下游戏经 wine / pressure-vessel 等包装层启动，实际进程名与启动命令不同
/// （stable 表现为 `D:\osu!.exe`），改按 `/proc` 匹配真实进程。
fn client_running(_client: LocalClient, executable: &Path) -> bool {
    #[cfg(windows)]
    {
        executable_running(executable, &running_executables())
    }
    #[cfg(not(windows))]
    {
        let _ = executable;
        crate::infrastructure::platform::game_process_running(&_client.to_string())
    }
}

fn client_from_str(value: &str) -> Option<LocalClient> {
    match value {
        "stable" => Some(LocalClient::Stable),
        "lazer" => Some(LocalClient::Lazer),
        _ => None,
    }
}

/// 判断目录是否为真正的 osu!lazer 安装内容。stable 与 lazer 的可执行文件
/// 同名（`osu!.exe`），仅凭它会把 stable 安装目录误认成 lazer。lazer 是
/// .NET 应用，目录中必有运行时配置 / 主程序集 / 自更新器版本文件之一。
fn is_lazer_install_directory(directory: &Path) -> bool {
    directory.join("osu!.exe").is_file()
        && [
            "osu!.runtimeconfig.json",
            "osu!.deps.json",
            "osu!.dll",
            "osu.Game.dll",
            "sq.version",
        ]
        .iter()
        .any(|name| directory.join(name).is_file())
}

/// 在安装根（含自更新布局的 `current/` 子目录）内查找 lazer 可执行文件。
/// 找不到真正具有 lazer 特征的安装内容时返回 `None`，绝不回落到 stable 的 exe。
fn lazer_executable_in(root: &Path) -> Option<PathBuf> {
    [root.join("current"), root.to_path_buf()]
        .into_iter()
        .find_map(|directory| {
            is_lazer_install_directory(&directory).then(|| directory.join("osu!.exe"))
        })
}

/// 解析客户端可执行文件路径。Windows 在安装根目录内查找（lazer 可能装在
/// `current/` 子目录）；Linux 忽略 `root`，返回平台启动命令名（如 `osu-wine`）。
pub(crate) fn executable(client: LocalClient, root: &str) -> Option<PathBuf> {
    #[cfg(not(windows))]
    {
        let _ = (client, root);
        crate::infrastructure::platform::game_command(&client.to_string()).map(PathBuf::from)
    }
    #[cfg(windows)]
    {
        let root = Path::new(root);
        if client == LocalClient::Lazer {
            lazer_executable_in(root)
        } else {
            let executable = root.join("osu!.exe");
            executable.is_file().then_some(executable)
        }
    }
}

/// 收集 Windows 注册表卸载项中所有 lazer 的安装位置。`opp-core` 的
/// `lazer_install_candidates()` 只返回第一个名称匹配的 osu! 卸载项，而
/// stable 的注册表名称也匹配；两者同时安装时可能拿到 stable 的目录。
#[cfg(windows)]
fn registered_lazer_install_locations() -> Vec<PathBuf> {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    };

    const KEYS: [&str; 2] = [
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ];
    let mut locations = Vec::new();
    let mut push = |location: PathBuf| {
        if !locations
            .iter()
            .any(|known: &PathBuf| same_executable(known, &location))
        {
            locations.push(location);
        }
    };
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let hive = RegKey::predef(hive);
        for key_name in KEYS {
            let Ok(uninstall) = hive.open_subkey(key_name) else {
                continue;
            };
            for subkey_name in uninstall.enum_keys().flatten() {
                let Ok(subkey) = uninstall.open_subkey(subkey_name) else {
                    continue;
                };
                let Ok(display_name) = subkey.get_value::<String, _>("DisplayName") else {
                    continue;
                };
                let display_name = display_name.to_ascii_lowercase();
                if !display_name.contains("osu") || !display_name.contains("lazer") {
                    continue;
                }
                if let Ok(location) = subkey.get_value::<String, _>("InstallLocation")
                    && !location.trim().is_empty()
                {
                    push(PathBuf::from(location.trim().trim_matches('"')));
                    continue;
                }
                if let Ok(uninstall) = subkey.get_value::<String, _>("UninstallString")
                    && let Some(directory) = uninstall_executable_directory(&uninstall)
                {
                    push(directory);
                }
            }
        }
    }
    locations
}

/// 从卸载命令中取出可执行文件所在目录，例如
/// `"D:\osu!\Update.exe" --uninstall` → `D:\osu!`。
#[cfg(windows)]
fn uninstall_executable_directory(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let executable = if let Some(rest) = value.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        value.split_whitespace().next()?
    };
    Path::new(executable).parent().map(Path::to_path_buf)
}

/// 解析客户端安装根与可执行文件。lazer 会先校验目录具有真正的 lazer 安装
/// 特征；数据源解析得到的安装根若被 stable 的注册表项抢占，则继续尝试平台
/// 候选目录与完整的 lazer 卸载项，避免把 `.osz` 交给 stable 导入。
pub(crate) fn resolve_client_install(
    local_analysis: &crate::features::local_analysis::LocalAnalysisService,
    client: LocalClient,
) -> Option<(PathBuf, PathBuf)> {
    #[cfg(not(windows))]
    {
        let _ = local_analysis;
        executable(client, "").map(|executable| (PathBuf::new(), executable))
    }
    #[cfg(windows)]
    {
        let source = local_analysis.source_status(client).ok();
        if client == LocalClient::Stable {
            let root = PathBuf::from(source?.install_root?);
            let executable = executable(client, &root.to_string_lossy())?;
            return Some((root, executable));
        }

        let mut roots = Vec::new();
        if let Some(source) = source {
            roots.extend(source.install_root.into_iter().map(PathBuf::from));
            roots.extend(source.data_root.into_iter().map(PathBuf::from));
        }
        roots.extend(crate::infrastructure::platform::lazer_install_candidates());
        let mut seen = std::collections::HashSet::new();
        let mut first_match = |roots: Vec<PathBuf>| {
            roots.into_iter().find_map(|root| {
                let key = root.to_string_lossy().to_ascii_lowercase();
                if !seen.insert(key) {
                    return None;
                }
                executable(client, &root.to_string_lossy()).map(|executable| (root, executable))
            })
        };
        if let Some(found) = first_match(roots) {
            return Some(found);
        }
        first_match(registered_lazer_install_locations())
    }
}

/// 扫描 stable 与 lazer 两个客户端的运行状态快照。Windows 需经
/// `local_analysis` 取安装根目录并拉起 PowerShell 查询进程，调用方应把
/// 本函数放入阻塞线程执行。
fn scan_game_status(
    local_analysis: &crate::features::local_analysis::LocalAnalysisService,
) -> GameStatusSnapshot {
    #[cfg(not(windows))]
    let _ = local_analysis;
    let detected_at = Utc::now();
    let clients = [LocalClient::Stable, LocalClient::Lazer]
        .into_iter()
        .map(|client| {
            let executable = {
                #[cfg(windows)]
                {
                    resolve_client_install(local_analysis, client).map(|(_, executable)| executable)
                }
                #[cfg(not(windows))]
                {
                    executable(client, "")
                }
            };
            GameClientStatus {
                client,
                running: executable
                    .as_deref()
                    .is_some_and(|path| client_running(client, path)),
                executable: executable.map(|path| path.display().to_string()),
                detected_at,
            }
        })
        .collect();
    GameStatusSnapshot { clients }
}

/// 判断是否有客户端由未运行转为运行（用于触发 tosu 自启等一次性动作）。
fn any_client_started(previous: &GameStatusSnapshot, next: &GameStatusSnapshot) -> bool {
    next.clients.iter().any(|after| {
        after.running
            && !previous
                .clients
                .iter()
                .any(|before| before.client == after.client && before.running)
    })
}

/// 遍历媒体目录为所有 `.osr` 建立指纹表：键为小写规范化的路径，值取自
/// 文件元数据（大小与修改时间），不读取文件内容。
fn replay_snapshot(
    state: &AppState,
    client: LocalClient,
) -> CommandResult<HashMap<String, ReplayFingerprint>> {
    let mut snapshot = HashMap::new();
    for root in media_roots(state, client)? {
        for entry in walkdir::WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
        {
            let path = entry.path();
            if !path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case("osr"))
            {
                continue;
            }
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let modified_at_millis = metadata
                .modified()
                .ok()
                .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
                .map(|value| value.as_millis())
                .unwrap_or_default();
            snapshot.insert(
                path.to_string_lossy().to_ascii_lowercase(),
                ReplayFingerprint {
                    path: path.display().to_string(),
                    size: metadata.len(),
                    modified_at_millis,
                },
            );
        }
    }
    Ok(snapshot)
}

/// 为新出现的回放生成描述：解析谱面哈希并查本地索引补全标题与玩家名。
/// 非 standard 模式（Danser 不支持）或谱面未索引时标记不可渲染并附原因。
fn describe_new_replay(state: &AppState, client: LocalClient, path: &str) -> NewReplayItem {
    let file_name = Path::new(path)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(path)
        .to_string();
    let result = (|| -> CommandResult<(Option<String>, Option<String>)> {
        let bytes = load_game_replay_file(client, path, state)?;
        if bytes.first().copied() != Some(0) {
            return Err(CommandError::new(
                "DANSER_RULESET_UNSUPPORTED",
                "Danser 仅支持 osu!standard 回放",
            ));
        }
        let (hash, username) = parse_replay_metadata(&bytes)?;
        let beatmap = state
            .local_analysis
            .find_beatmap_by_md5(client, &hash)?
            .ok_or_else(|| {
                CommandError::new(
                    "REPLAY_BEATMAP_NOT_INDEXED",
                    "未在本地谱面索引中找到对应谱面",
                )
            })?;
        Ok((
            Some(format!(
                "{} — {} [{}]",
                beatmap.artist_unicode, beatmap.title_unicode, beatmap.difficulty_name
            )),
            Some(username),
        ))
    })();
    match result {
        Ok((beatmap_title, username)) => NewReplayItem {
            path: path.into(),
            file_name,
            beatmap_title,
            username,
            renderable: true,
            reason: None,
        },
        Err(error) => NewReplayItem {
            path: path.into(),
            file_name,
            beatmap_title: None,
            username: None,
            renderable: false,
            reason: Some(error.message),
        },
    }
}

/// 比较前后两份指纹表，返回新增或大小/修改时间发生变化的回放路径（已排序）。
fn changed_replay_paths(
    before: &HashMap<String, ReplayFingerprint>,
    current: &HashMap<String, ReplayFingerprint>,
) -> Vec<String> {
    let mut paths: Vec<String> = current
        .iter()
        .filter(|(path, fingerprint)| before.get(*path) != Some(*fingerprint))
        .map(|(_, fingerprint)| fingerprint.path.clone())
        .collect();
    paths.sort();
    paths
}

/// 客户端启停时的回放差分：启动时记录指纹基线，退出时与当前指纹差分，
/// 把本次游玩新产生的回放经 `new-replays-detected` 事件广播给前端。
fn handle_replay_transition(
    previous: &GameStatusSnapshot,
    next: &GameStatusSnapshot,
    monitor: &GameMonitorRuntime,
    state: &AppState,
) {
    for after in &next.clients {
        let was_running = previous
            .clients
            .iter()
            .find(|before| before.client == after.client)
            .is_some_and(|before| before.running);
        if after.running && !was_running {
            if let Ok(before) = replay_snapshot(state, after.client)
                && let Ok(mut sessions) = monitor.replay_sessions.lock()
            {
                sessions.insert(
                    after.client,
                    ReplayWatchSession {
                        started_at: Utc::now(),
                        before,
                    },
                );
            }
        } else if !after.running && was_running {
            let session = monitor
                .replay_sessions
                .lock()
                .ok()
                .and_then(|mut sessions| sessions.remove(&after.client));
            let Some(session) = session else {
                continue;
            };
            let Ok(current) = replay_snapshot(state, after.client) else {
                continue;
            };
            let paths = changed_replay_paths(&session.before, &current);
            let replays: Vec<NewReplayItem> = paths
                .iter()
                .map(|path| describe_new_replay(state, after.client, path))
                .collect();
            if !replays.is_empty() {
                opp_core::emit(
                    "new-replays-detected",
                    &NewReplaysDetected {
                        client: after.client,
                        started_at: session.started_at,
                        detected_at: Utc::now(),
                        replays,
                    },
                );
            }
        }
    }
}

/// 启动应用生命周期的后台监视循环：每秒扫描客户端状态，仅在状态变化时
/// 联动回放差分、tosu 自启、覆盖层显隐并广播 `game-status-changed` 事件。
/// Launch the app-lifetime monitor. The event is emitted only when a client
/// changes state; the command always returns the most recent snapshot.
pub fn start_game_monitor(
    local_analysis: Arc<crate::features::local_analysis::LocalAnalysisService>,
    monitor: Arc<GameMonitorRuntime>,
    app: AppHandle,
) {
    opp_core::runtime::spawn(async move {
        loop {
            // 纯音频模式下且无客户端在运行时跳过扫描，避免无谓的进程查询。
            if app
                .state::<AppState>()
                .music_only
                .load(std::sync::atomic::Ordering::Relaxed)
                && monitor
                    .current
                    .lock()
                    .is_ok_and(|status| status.clients.iter().all(|client| !client.running))
            {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            let service = local_analysis.clone();
            // 扫描在 Windows 上要等待 PowerShell 子进程，放入阻塞线程池执行。
            let next = tokio::task::spawn_blocking(move || scan_game_status(&service))
                .await
                .unwrap_or_else(|_| GameStatusSnapshot {
                    clients: Vec::new(),
                });
            let (changed, game_started, previous) = monitor
                .current
                .lock()
                .map(|mut current| {
                    let previous = current.clone();
                    let changed = current.clients.len() != next.clients.len()
                        || current
                            .clients
                            .iter()
                            .zip(&next.clients)
                            .any(|(before, after)| {
                                before.client != after.client
                                    || before.running != after.running
                                    || before.executable != after.executable
                            });
                    let game_started = any_client_started(&current, &next);
                    *current = next.clone();
                    (changed, game_started, previous)
                })
                .unwrap_or((
                    false,
                    false,
                    GameStatusSnapshot {
                        clients: Vec::new(),
                    },
                ));
            if changed {
                let state = app.state::<AppState>();
                handle_replay_transition(&previous, &next, &monitor, &state);
                if game_started
                    && app
                        .state::<AppState>()
                        .store
                        .settings_snapshot()
                        .map(|saved| saved.launch_tosu_on_game_detect)
                        .unwrap_or(false)
                {
                    let state = app.state::<AppState>();
                    let _ = start_managed_tosu(&state, app.clone());
                }
                // 覆盖层跟随游戏启停显示/隐藏；内部自行读取设置判断是否启用。
                crate::features::overlay::service::on_game_status(
                    &app,
                    next.clients.iter().any(|client| client.running),
                );
                opp_core::emit("game-status-changed", &next);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

/// 启动目标：Windows 需以安装目录作为工作目录；Linux 直接执行命令名。
struct LaunchTarget {
    exe: PathBuf,
    working_dir: Option<PathBuf>,
}

/// 构造 lazer 的谱面跳转 URI（`osu://b/<beatmap_id>`），ID 必须为正整数。
pub(crate) fn lazer_beatmap_uri(beatmap_id: i32) -> CommandResult<String> {
    if beatmap_id <= 0 {
        return Err(CommandError::new(
            "INVALID_BEATMAP_ID",
            "谱面 ID 必须为正整数",
        ));
    }
    Ok(format!("osu://b/{beatmap_id}"))
}

/// 解析要启动/识别的客户端可执行文件。Windows 用安装目录内的 exe（并记录工作目录）；
/// Linux 用系统命令名（`osu-wine` / `osu-lazer`），无需安装目录。
fn game_launch_target(client: LocalClient, state: &AppState) -> CommandResult<LaunchTarget> {
    #[cfg(windows)]
    {
        let (root, exe) =
            resolve_client_install(&state.local_analysis, client).ok_or_else(|| {
                CommandError::new(
                    "GAME_NOT_FOUND",
                    format!("未找到 osu! {client} 的有效安装目录或可执行文件"),
                )
            })?;
        Ok(LaunchTarget {
            exe,
            working_dir: Some(root),
        })
    }
    #[cfg(not(windows))]
    {
        let _ = state;
        let exe = executable(client, "").ok_or_else(|| {
            CommandError::new("GAME_NOT_FOUND", format!("未找到 osu! {client} 启动命令"))
        })?;
        Ok(LaunchTarget {
            exe,
            working_dir: None,
        })
    }
}

/// 汇总客户端的媒体搜索目录：安装根/数据根及其 `files/` 子目录、AppData
/// 下按客户端命名的目录，全部规范化并去重。
pub(crate) fn media_roots(state: &AppState, client: LocalClient) -> CommandResult<Vec<PathBuf>> {
    let source = state.local_analysis.source_status(client)?;
    let mut roots = Vec::new();
    let mut add = |path: PathBuf| {
        if let Ok(path) = path.canonicalize()
            && path.is_dir()
            && !roots.iter().any(|item: &PathBuf| item == &path)
        {
            roots.push(path);
        }
    };
    let add_base = |base: PathBuf, add: &mut dyn FnMut(PathBuf)| {
        // "exports" is lazer's export target (`LegacyExporter` writes every
        // export, including .osr scores, to `<data root>/exports/`) - without
        // it lazer-exported replays are invisible to the picker and rejected
        // by the path gate.
        for name in [
            "Screenshots",
            "screenshots",
            "Replays",
            "replays",
            "exports",
            "Exports",
        ] {
            add(base.join(name));
        }
        let files = base.join("files");
        for name in ["Screenshots", "screenshots", "Replays", "replays"] {
            add(files.join(name));
        }
    };
    for root in source.install_root.into_iter().chain(source.data_root) {
        add_base(PathBuf::from(root), &mut add);
    }
    let app_names = if client == LocalClient::Stable {
        vec!["osu!"]
    } else {
        vec!["osu", "osu!"]
    };
    for env_name in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(app_data) = std::env::var_os(env_name) {
            for name in &app_names {
                add_base(PathBuf::from(&app_data).join(name), &mut add);
            }
        }
    }
    Ok(roots)
}

pub(crate) fn within_root(candidate: &Path, root: &Path) -> bool {
    // 媒体读取前验证规范化后的路径归属，阻止前端构造路径越界访问。
    let candidate = candidate.to_string_lossy().to_ascii_lowercase();
    let root = root.to_string_lossy().to_ascii_lowercase();
    candidate == root
        || candidate.starts_with(&(root.clone() + "\\"))
        || candidate.starts_with(&(root + "/"))
}

/// 剥离 Windows 规范化路径的 `\\?\` / `//?/` 前缀，仅供前端展示与回传。
pub(crate) fn media_path_for_ui(path: &Path) -> String {
    let value = path.display().to_string();
    value
        .strip_prefix("\\\\?\\")
        .or_else(|| value.strip_prefix("//?/"))
        .unwrap_or(&value)
        .to_string()
}

/// 读取回放原始字节。路径门禁：位于媒体目录内，或此前经文件选择器登记进
/// `selected_replays` 白名单；其余路径一律拒绝。
pub(crate) fn load_game_replay_file(
    client: LocalClient,
    path: &str,
    state: &AppState,
) -> CommandResult<Vec<u8>> {
    let candidate = PathBuf::from(path)
        .canonicalize()
        .map_err(|error| CommandError::new("REPLAY_NOT_FOUND", error.to_string()))?;
    let selected = state
        .game_session
        .selected_replays
        .lock()
        .map_err(|_| CommandError::new("SESSION_LOCKED", "素材状态不可用"))?
        .contains(&candidate);
    if !selected
        && !media_roots(state, client)?
            .iter()
            .any(|root| within_root(&candidate, root))
    {
        return Err(CommandError::new(
            "REPLAY_PATH_NOT_ALLOWED",
            "请通过文件选择器选择此回放",
        ));
    }
    replay_files::read_replay(&candidate)
}

/// 解析 `.osr` 头部：跳过 1 字节模式与 4 字节版本后，读取谱面 MD5 与玩家
/// 名两个字符串（0x0b 标记 + ULEB128 长度前缀，0x00 表示空串）。
pub(crate) fn parse_replay_metadata(bytes: &[u8]) -> CommandResult<(String, String)> {
    fn read_string(bytes: &[u8], offset: &mut usize) -> CommandResult<String> {
        let marker = *bytes
            .get(*offset)
            .ok_or_else(|| CommandError::new("REPLAY_PARSE_FAILED", "回放文件结构不完整"))?;
        *offset += 1;
        if marker == 0 {
            return Ok(String::new());
        }
        if marker != 0x0b {
            return Err(CommandError::new(
                "REPLAY_PARSE_FAILED",
                "回放文件字符串标记无效",
            ));
        }
        let mut length = 0usize;
        let mut shift = 0;
        loop {
            let byte = *bytes.get(*offset).ok_or_else(|| {
                CommandError::new("REPLAY_PARSE_FAILED", "回放文件长度字段不完整")
            })?;
            *offset += 1;
            length |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift > usize::BITS - 7 {
                return Err(CommandError::new(
                    "REPLAY_PARSE_FAILED",
                    "回放文件字符串过长",
                ));
            }
        }
        let end = offset
            .checked_add(length)
            .ok_or_else(|| CommandError::new("REPLAY_PARSE_FAILED", "回放文件长度溢出"))?;
        let value = std::str::from_utf8(
            bytes
                .get(*offset..end)
                .ok_or_else(|| CommandError::new("REPLAY_PARSE_FAILED", "回放文件字符串越界"))?,
        )
        .map_err(|_| CommandError::new("REPLAY_PARSE_FAILED", "回放文件字符串编码无效"))?
        .to_string();
        *offset = end;
        Ok(value)
    }
    if bytes.len() < 5 {
        return Err(CommandError::new("REPLAY_PARSE_FAILED", "回放文件过短"));
    }
    let mut offset = 5;
    let beatmap_hash = read_string(bytes, &mut offset)?;
    let username = read_string(bytes, &mut offset)?;
    Ok((beatmap_hash, username))
}

// Media libraries can contain years of replays and screenshots. Keep all
// filesystem traversal and decoding away from the window event loop.
/// 列出客户端媒体库中的回放与截图，按修改时间倒序最多返回 200 项。
#[tauri::command(async)]
pub fn list_game_media(
    client: LocalClient,
    state: State<'_, AppState>,
) -> CommandResult<Vec<GameMediaItem>> {
    let mut items = Vec::new();
    for root in media_roots(&state, client)? {
        let entries = fs::read_dir(&root)
            .map_err(|error| CommandError::new("MEDIA_READ_FAILED", error.to_string()))?;
        for entry in entries {
            let entry =
                entry.map_err(|error| CommandError::new("MEDIA_READ_FAILED", error.to_string()))?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let kind = if ext == "osr" {
                "replay"
            } else if ["png", "jpg", "jpeg", "webp"].contains(&ext.as_str()) {
                "screenshot"
            } else {
                continue;
            };
            let metadata = fs::metadata(&path)
                .map_err(|e| CommandError::new("MEDIA_READ_FAILED", e.to_string()))?;
            items.push(GameMediaItem {
                client,
                path: media_path_for_ui(&path),
                kind: kind.into(),
                modified_at: metadata
                    .modified()
                    .ok()
                    .map(chrono::DateTime::<Utc>::from)
                    .map(|d| d.to_rfc3339()),
                size: metadata.len(),
            });
        }
    }
    items.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
    items.truncate(200);
    Ok(items)
}

/// 读取回放文件并以 Base64 返回原始字节（供前端转交 o!rdr 渲染）。
/// 仅允许位于媒体目录内且扩展名为 `.osr` 的文件。
#[tauri::command(async)]
pub fn read_game_replay(
    client: LocalClient,
    path: String,
    state: State<'_, AppState>,
) -> CommandResult<GameReplayPayload> {
    let candidate = PathBuf::from(&path)
        .canonicalize()
        .map_err(|e| CommandError::new("REPLAY_NOT_FOUND", e.to_string()))?;
    let allowed = media_roots(&state, client)?.into_iter().any(|root| {
        within_root(&candidate, &root)
            && candidate
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case("osr"))
    });
    if !allowed {
        return Err(CommandError::new(
            "REPLAY_PATH_NOT_ALLOWED",
            "回放文件不在 osu! 数据目录内",
        ));
    }
    let bytes = load_game_replay_file(client, &path, &state)?;
    Ok(GameReplayPayload {
        path: media_path_for_ui(&candidate),
        file_name: candidate
            .file_name()
            .and_then(|x| x.to_str())
            .unwrap_or("replay.osr")
            .into(),
        bytes_base64: STANDARD.encode(bytes),
        video_ready: false,
        note: "已读取原始 .osr 数据；可在“回放渲染”页面提交给 o!rdr 生成视频。".into(),
    })
}

/// 解析回放元数据并匹配本地谱面索引，返回模式、玩家、谱面信息，以及
/// `submitted`（能否给出已上架谱面的 `beatmap_id`）。
#[tauri::command(async)]
pub fn inspect_game_replay(
    client: LocalClient,
    path: String,
    state: State<'_, AppState>,
) -> CommandResult<ReplayMapInfo> {
    let span = crate::infrastructure::logging::global()
        .map(|logger| logger.operation("game_session", "inspect_game_replay"));
    let result = (|| {
        let bytes = load_game_replay_file(client, &path, &state)?;
        let (beatmap_hash, username) = parse_replay_metadata(&bytes)?;
        let beatmap = state
            .local_analysis
            .find_beatmap_by_md5(client, &beatmap_hash)?;
        Ok(ReplayMapInfo {
            ruleset: replay_files::replay_ruleset(&bytes)?,
            path,
            beatmap_hash: beatmap_hash.clone(),
            username,
            beatmap_id: beatmap.as_ref().and_then(|map| map.beatmap_id),
            beatmap_resource_id: beatmap.as_ref().map(|map| map.resource.resource_id.clone()),
            beatmap_title: beatmap.as_ref().map(|map| {
                format!(
                    "{} — {} [{}]",
                    map.artist_unicode, map.title_unicode, map.difficulty_name
                )
            }),
            submitted: beatmap.as_ref().and_then(|map| map.beatmap_id).is_some(),
        })
    })();
    crate::infrastructure::logging::finish_span(span, result)
}

/// 读取截图并以 Base64 返回：扩展名须在允许列表内、路径位于媒体目录、
/// 且不超过 64 MB。
#[tauri::command(async)]
pub fn read_game_screenshot(
    client: LocalClient,
    path: String,
    state: State<'_, AppState>,
) -> CommandResult<GameScreenshotPayload> {
    let candidate = PathBuf::from(&path)
        .canonicalize()
        .map_err(|e| CommandError::new("SCREENSHOT_NOT_FOUND", e.to_string()))?;
    let ext = candidate
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let allowed_ext = ["png", "jpg", "jpeg", "webp"].contains(&ext.as_str());
    let allowed = media_roots(&state, client)?
        .into_iter()
        .any(|root| within_root(&candidate, &root))
        && allowed_ext;
    if !allowed {
        return Err(CommandError::new(
            "SCREENSHOT_PATH_NOT_ALLOWED",
            "截图文件不在 osu! 数据目录内",
        ));
    }
    let metadata = fs::metadata(&candidate)
        .map_err(|error| CommandError::new("SCREENSHOT_READ_FAILED", error.to_string()))?;
    if metadata.len() > 64 * 1024 * 1024 {
        return Err(CommandError::new(
            "SCREENSHOT_TOO_LARGE",
            "截图文件超过 64 MB，请使用资源管理器直接查看",
        ));
    }
    let mime_type = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => "image/png",
    }
    .into();
    let bytes = fs::read(&candidate)
        .map_err(|e| CommandError::new("SCREENSHOT_READ_FAILED", e.to_string()))?;
    Ok(GameScreenshotPayload {
        path: media_path_for_ui(&candidate),
        file_name: candidate
            .file_name()
            .and_then(|x| x.to_str())
            .unwrap_or("screenshot.png")
            .into(),
        mime_type,
        bytes_base64: STANDARD.encode(bytes),
    })
}

// 路径比较、回放差分与 UI 路径前缀剥离的纯函数单测。
#[cfg(test)]
mod tests {
    use std::{collections::HashMap, path::Path};

    use super::{
        ReplayFingerprint, changed_replay_paths, is_lazer_install_directory, lazer_executable_in,
        media_path_for_ui, same_executable,
    };

    #[test]
    fn matches_windows_executables_without_case_sensitivity() {
        assert!(same_executable(
            Path::new("C:/Games/osu!/osu!.exe"),
            Path::new("c:/games/OSU!/OSU!.EXE")
        ));
    }

    #[test]
    fn replay_diff_includes_new_and_modified_files_only() {
        let fingerprint = |path: &str, size, modified_at_millis| ReplayFingerprint {
            path: path.into(),
            size,
            modified_at_millis,
        };
        let before = HashMap::from([
            ("same.osr".into(), fingerprint("same.osr", 10, 1)),
            ("changed.osr".into(), fingerprint("changed.osr", 10, 1)),
        ]);
        let current = HashMap::from([
            ("same.osr".into(), fingerprint("same.osr", 10, 1)),
            ("changed.osr".into(), fingerprint("changed.osr", 20, 2)),
            ("new.osr".into(), fingerprint("new.osr", 30, 3)),
        ]);
        assert_eq!(
            changed_replay_paths(&before, &current),
            vec!["changed.osr", "new.osr"]
        );
    }

    #[test]
    fn media_paths_do_not_expose_windows_extended_prefixes() {
        assert_eq!(
            media_path_for_ui(Path::new(r"\\?\D:\osu!\Screenshots\capture.png")),
            r"D:\osu!\Screenshots\capture.png"
        );
    }

    /// stable 的安装目录同样包含 `osu!.exe`，不能被当成 lazer 启动。
    #[test]
    fn stable_install_directory_is_not_a_lazer_install_directory() {
        let stable = tempfile::tempdir().unwrap();
        std::fs::write(stable.path().join("osu!.exe"), []).unwrap();
        std::fs::create_dir(stable.path().join("Songs")).unwrap();
        assert!(!is_lazer_install_directory(stable.path()));
        assert!(lazer_executable_in(stable.path()).is_none());
    }

    /// 安装器直接布局与自更新 `current/` 布局都应解析到 lazer 的 exe。
    #[test]
    fn resolves_both_lazer_install_layouts() {
        let direct = tempfile::tempdir().unwrap();
        std::fs::write(direct.path().join("osu!.exe"), []).unwrap();
        std::fs::write(direct.path().join("osu!.runtimeconfig.json"), b"{}").unwrap();
        assert_eq!(
            lazer_executable_in(direct.path()),
            Some(direct.path().join("osu!.exe"))
        );

        let updating = tempfile::tempdir().unwrap();
        let current = updating.path().join("current");
        std::fs::create_dir(&current).unwrap();
        std::fs::write(updating.path().join("osu!.exe"), []).unwrap();
        std::fs::write(current.join("osu!.exe"), []).unwrap();
        std::fs::write(current.join("osu!.runtimeconfig.json"), b"{}").unwrap();
        assert_eq!(
            lazer_executable_in(updating.path()),
            Some(current.join("osu!.exe"))
        );
    }

    /// Windows 上若安装根被 stable 抢占，lazer 的 exe 解析必须失败而不是返回 stable。
    #[cfg(windows)]
    #[test]
    fn lazer_executable_resolution_rejects_stable_root() {
        let stable = tempfile::tempdir().unwrap();
        std::fs::write(stable.path().join("osu!.exe"), []).unwrap();
        let root = stable.path().to_string_lossy();
        assert!(super::executable(super::LocalClient::Lazer, &root).is_none());
        assert_eq!(
            super::executable(super::LocalClient::Stable, &root),
            Some(stable.path().join("osu!.exe"))
        );
    }
}

// lazer 跳转 URI 仅接受正整数 ID。
#[cfg(test)]
mod lazer_uri_tests {
    #[test]
    fn exact_difficulty_uri_only_accepts_positive_ids() {
        assert_eq!(super::lazer_beatmap_uri(12345).unwrap(), "osu://b/12345");
        assert!(super::lazer_beatmap_uri(0).is_err());
        assert!(super::lazer_beatmap_uri(-1).is_err());
    }
}
