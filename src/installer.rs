//! Per-user install (no admin needed), uninstall, and "start with Windows".
//!
//! Installing copies the .exe to `%LOCALAPPDATA%\Programs\Autostart Manager`, adds
//! a Start Menu shortcut and registers an entry in "Installed apps" so it can be
//! removed the normal way.

use crate::sources::scheduled_tasks::{self, NewTask, MANAGED_FOLDER};
use crate::store::StartMode;
use std::path::{Path, PathBuf};
use winreg::enums::*;
use winreg::RegKey;

pub const APP_NAME: &str = "Autostart Manager";
/// Name of our own value under the HKCU Run key.
pub const RUN_VALUE: &str = "AutostartManager";
const SELF_TASK: &str = "Autostart Manager (elevated)";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AutostartManager";

pub fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Programs").join(APP_NAME)
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("autostart-manager.exe")
}

fn shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs").join(format!("{APP_NAME}.lnk")))
}

pub fn is_installed() -> bool {
    installed_exe().exists() && RegKey::predef(HKEY_CURRENT_USER).open_subkey(UNINSTALL_KEY).is_ok()
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
    }
}

/// True when this process is the installed copy.
pub fn running_installed() -> bool {
    std::env::current_exe().map(|e| same_file(&e, &installed_exe())).unwrap_or(false)
}

/// The executable that autostart entries should point at.
fn autostart_exe() -> PathBuf {
    if is_installed() {
        installed_exe()
    } else {
        std::env::current_exe().unwrap_or_else(|_| installed_exe())
    }
}

pub fn install() -> Result<PathBuf, String> {
    let src = std::env::current_exe().map_err(|e| format!("Cannot locate this program: {e}"))?;
    let dir = install_dir();
    let dest = installed_exe();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    if !same_file(&src, &dest) {
        std::fs::copy(&src, &dest).map_err(|e| {
            format!("Cannot copy to {}: {e}. If Autostart Manager is running from there, quit it from the tray first.", dest.display())
        })?;
    }
    if let Some(lnk) = shortcut_path() {
        create_shortcut(&lnk, &dest, &dir)?;
    }

    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(UNINSTALL_KEY)
        .map_err(|e| format!("Registry error: {e}"))?;
    let exe = dest.display().to_string();
    let size_kb = std::fs::metadata(&dest).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    let set = |name: &str, value: &str| key.set_value(name, &value.to_string()).map_err(|e| format!("Registry error: {e}"));
    set("DisplayName", APP_NAME)?;
    set("DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    set("Publisher", "Autostart Manager")?;
    set("InstallLocation", &dir.display().to_string())?;
    set("DisplayIcon", &exe)?;
    set("UninstallString", &format!("\"{exe}\" --uninstall"))?;
    set("QuietUninstallString", &format!("\"{exe}\" --uninstall --quiet"))?;
    let _ = key.set_value("NoModify", &1u32);
    let _ = key.set_value("NoRepair", &1u32);
    let _ = key.set_value("EstimatedSize", &size_kb);
    Ok(dest)
}

pub fn uninstall() -> Result<(), String> {
    let _ = apply_start_mode(StartMode::Off);
    if let Some(lnk) = shortcut_path() {
        let _ = std::fs::remove_file(lnk);
    }
    let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);

    // A running .exe cannot delete itself, so hand the folder to a short-lived
    // command that waits for us to exit first.
    let dir = install_dir();
    if dir.exists() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Wait for this process to exit, then remove the folder; try once more in
        // case the file is still locked for a moment.
        let d = dir.display();
        let script = format!(
            "ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{d}\" & if exist \"{d}\" (ping -n 5 127.0.0.1 >nul & rmdir /s /q \"{d}\")"
        );
        // raw_arg: cmd.exe does not understand the quote escaping Rust applies to
        // ordinary arguments, and the path needs its quotes intact.
        std::process::Command::new("cmd")
            .arg("/c")
            .raw_arg(&script)
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Could not schedule folder removal: {e}"))?;
    }
    Ok(())
}

fn create_shortcut(lnk: &Path, target: &Path, workdir: &Path) -> Result<(), String> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        let inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let r = (|| -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(target.as_os_str()))?;
            link.SetWorkingDirectory(&HSTRING::from(workdir.as_os_str()))?;
            link.SetDescription(&HSTRING::from("See and control everything that starts with Windows"))?;
            let file: IPersistFile = link.cast()?;
            file.Save(&HSTRING::from(lnk.as_os_str()), true)
        })();
        if inited {
            CoUninitialize();
        }
        r.map_err(|e| format!("Could not create the Start Menu shortcut: {e}"))
    }
}

fn self_task_path() -> String {
    format!("\\{MANAGED_FOLDER}\\{SELF_TASK}")
}

/// What is actually configured right now (the setting can drift if the user
/// removes the entry by hand).
pub fn current_start_mode() -> StartMode {
    if scheduled_tasks::task_exists(&self_task_path()) {
        return StartMode::Elevated;
    }
    let has_run = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok();
    if has_run { StartMode::Normal } else { StartMode::Off }
}

/// Make the app start (hidden in the tray) at logon, or stop doing so.
pub fn apply_start_mode(mode: StartMode) -> Result<(), String> {
    let exe = autostart_exe();
    let run = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_READ | KEY_WRITE)
        .map_err(|e| format!("Registry error: {e}"))?;
    let remove_run = || {
        let _ = run.delete_value(RUN_VALUE);
    };
    let remove_task = || -> Result<(), String> {
        if scheduled_tasks::task_exists(&self_task_path()) {
            scheduled_tasks::delete_task(&self_task_path())?;
        }
        Ok(())
    };
    match mode {
        StartMode::Off => {
            remove_run();
            remove_task()
        }
        StartMode::Normal => {
            remove_task()?;
            run.set_value(RUN_VALUE, &format!("\"{}\" --tray", exe.display()))
                .map_err(|e| format!("Registry error: {e}"))
        }
        StartMode::Elevated => {
            if !crate::elevation::is_elevated() {
                return Err("Starting elevated needs administrator rights once, to create the task. Relaunch as administrator and choose it again.".into());
            }
            let exe_s = exe.display().to_string();
            let dir = exe.parent().map(|p| p.display().to_string());
            scheduled_tasks::create_logon_task(&NewTask {
                name: SELF_TASK,
                exe: &exe_s,
                args: "--tray",
                workdir: dir.as_deref(),
                delay_minutes: 0,
                highest: true,
                description: "Starts Autostart Manager in the tray with administrator rights so its watcher can manage all-users entries and services.",
            })?;
            remove_run();
            Ok(())
        }
    }
}
