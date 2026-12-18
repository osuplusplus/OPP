//! Windows 便携版首次启动时创建桌面快捷方式。安装版使用 NSIS 完成页上的选项。

use std::{env, fs, io, path::Path};

use tauri::Manager;
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistFile,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{HSTRING, Interface, w},
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

use crate::{
    error::{CommandError, CommandResult},
    infrastructure::logging::{LogSpan, finish_span, global},
};

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OPP";
const MARKER: &str = "desktop-shortcut-initialized";

pub(crate) fn initialize(app: &tauri::AppHandle, app_data_dir: &Path) {
    if cfg!(debug_assertions) {
        return;
    }
    let app = app.clone();
    let marker = app_data_dir.join(MARKER);
    tauri::async_runtime::spawn_blocking(move || {
        let span = global().map(|logger| logger.operation("desktop_shortcut", "initialize"));
        let result = initialize_once(&app, &marker, span.as_ref());
        let _ = finish_span(span, result);
    });
}

fn initialize_once(
    app: &tauri::AppHandle,
    marker: &Path,
    span: Option<&LogSpan>,
) -> CommandResult<()> {
    let initialized = marker.try_exists();
    if let Some(span) = span {
        span.fs_op("exists", marker, &initialized);
    }
    if initialized.map_err(shortcut_error)? {
        return Ok(());
    }

    let executable = env::current_exe().map_err(shortcut_error)?;
    if is_nsis_install(&executable).map_err(shortcut_error)? {
        return Ok(());
    }

    let shortcut = app
        .path()
        .desktop_dir()
        .map_err(shortcut_error)?
        .join("OPP.lnk");
    let exists = shortcut.try_exists();
    if let Some(span) = span {
        span.fs_op("exists", &shortcut, &exists);
    }
    if !exists.map_err(shortcut_error)? {
        let result = create_link(&executable, &shortcut);
        if let Some(span) = span {
            span.fs_op("create", &shortcut, &result);
        }
        result.map_err(shortcut_error)?;
    }

    let result = fs::write(marker, []);
    if let Some(span) = span {
        span.fs_op("write", marker, &result);
    }
    result.map_err(shortcut_error)
}

fn shortcut_error(error: impl std::error::Error) -> CommandError {
    CommandError::from_error("DESKTOP_SHORTCUT_ERROR", error)
}

fn is_nsis_install(executable: &Path) -> io::Result<bool> {
    let icon = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(UNINSTALL_KEY)
        .and_then(|key| key.get_value::<String, _>("DisplayIcon"));
    let icon = match icon {
        Ok(icon) => icon,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let installed = match fs::canonicalize(icon.trim_matches('"')) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    Ok(installed == executable.canonicalize()?)
}

fn create_link(executable: &Path, shortcut: &Path) -> windows::core::Result<()> {
    let target = HSTRING::from(executable.as_os_str());
    let filename = HSTRING::from(shortcut.as_os_str());
    // The worker initializes COM and releases the interfaces on the same thread.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&target)?;
            link.SetDescription(w!("OPP"))?;
            if let Some(directory) = executable.parent() {
                link.SetWorkingDirectory(&HSTRING::from(directory.as_os_str()))?;
            }
            link.cast::<IPersistFile>()?.Save(&filename, true)
        })();
        CoUninitialize();
        result
    }
}
