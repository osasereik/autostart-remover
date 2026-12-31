//! Windows services. "Enabled" means start type Automatic; disabling sets it to
//! Manual, which keeps the service usable on demand but stops it launching at boot.

use crate::model::{exe_from_command, expand_env, is_windows_path, Scope, Source, StartupItem};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW,
    QueryServiceStatus, ENUM_SERVICE_TYPE, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_AUTO_START,
    SERVICE_CHANGE_CONFIG, SERVICE_CONTROL_STOP, SERVICE_DEMAND_START, SERVICE_ERROR, SERVICE_NO_CHANGE,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED,
};
use winreg::enums::*;
use winreg::RegKey;

const SERVICES_KEY: &str = r"SYSTEM\CurrentControlSet\Services";

pub fn scan() -> Result<Vec<StartupItem>, String> {
    let root = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(SERVICES_KEY, KEY_READ | KEY_WOW64_64KEY)
        .map_err(|e| format!("Cannot open services key: {e}"))?;

    let scm = ScmHandle::open(SC_MANAGER_CONNECT).ok();
    let mut out = Vec::new();

    for name in root.enum_keys().flatten() {
        let Ok(key) = root.open_subkey_with_flags(&name, KEY_READ | KEY_WOW64_64KEY) else { continue };
        let svc_type: u32 = key.get_value("Type").unwrap_or(0);
        // 0x10 own process, 0x20 shared process, 0x40/0x50/0x60 per-user services.
        // 0x1 / 0x2 are drivers; skip those.
        if svc_type & 0xF0 == 0 {
            continue;
        }
        let start: u32 = key.get_value("Start").unwrap_or(3);
        if !(2..=4).contains(&start) {
            continue;
        }
        let image: String = key.get_value("ImagePath").unwrap_or_default();
        let command = expand_env(&image);
        let exe_path = exe_from_command(&command);
        let display = key
            .get_value::<String, _>("DisplayName")
            .ok()
            .map(|d| resolve_indirect(&d))
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| name.clone());
        let description = key
            .get_value::<String, _>("Description")
            .ok()
            .map(|d| resolve_indirect(&d))
            .unwrap_or_default();
        let delayed: u32 = key.get_value("DelayedAutostart").unwrap_or(0);

        let start_label = match (start, delayed) {
            (2, 1) => "Automatic (delayed start)",
            (2, _) => "Automatic",
            (3, _) => "Manual",
            _ => "Disabled",
        };
        let running = scm
            .as_ref()
            .and_then(|s| s.is_running(&name))
            .map(|r| if r { "running" } else { "stopped" })
            .unwrap_or("status unknown");

        let is_windows = exe_path.as_deref().map(is_windows_path).unwrap_or(true);
        let mut details = format!("{start_label}, {running} · Service name: {name}");
        if !description.is_empty() && !description.starts_with('@') {
            details.push('\n');
            details.push_str(&description);
        }

        out.push(StartupItem {
            id: format!("svc|{name}"),
            name: display,
            command,
            exe_path,
            source: Source::Service,
            scope: Scope::AllUsers,
            location: name,
            enabled: start == 2,
            can_toggle: true,
            can_delete: false,
            is_windows,
            details,
        });
    }
    Ok(out)
}

/// Resolve `@C:\path\file.dll,-123` resource strings to text when possible.
fn resolve_indirect(s: &str) -> String {
    if !s.starts_with('@') {
        return s.to_string();
    }
    use windows::Win32::UI::Shell::SHLoadIndirectString;
    let expanded = expand_env(s);
    let src = HSTRING::from(expanded.as_str());
    let mut buf = [0u16; 1024];
    let ok = unsafe { SHLoadIndirectString(PCWSTR(src.as_ptr()), &mut buf, None) }.is_ok();
    if ok {
        let out = crate::sources::startup_folder::wide_to_string(&buf);
        if !out.is_empty() {
            return out;
        }
    }
    // Driver-package strings look like `@oem45.inf,%Key%;Fallback text`.
    if let Some((_, fallback)) = expanded.rsplit_once(';') {
        if !fallback.trim().is_empty() {
            return fallback.trim().to_string();
        }
    }
    String::new()
}

struct ScmHandle(SC_HANDLE);

impl ScmHandle {
    fn open(access: u32) -> windows::core::Result<Self> {
        unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access).map(Self) }
    }

    fn open_service(&self, name: &str, access: u32) -> windows::core::Result<ServiceHandle> {
        let n = HSTRING::from(name);
        unsafe { OpenServiceW(self.0, PCWSTR(n.as_ptr()), access).map(ServiceHandle) }
    }

    fn is_running(&self, name: &str) -> Option<bool> {
        let svc = self.open_service(name, SERVICE_QUERY_STATUS).ok()?;
        let mut status = SERVICE_STATUS::default();
        unsafe { QueryServiceStatus(svc.0, &mut status).ok()? };
        Some(status.dwCurrentState == SERVICE_RUNNING)
    }
}

impl Drop for ScmHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

struct ServiceHandle(SC_HANDLE);

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn friendly(e: windows::core::Error) -> String {
    if e.code().0 as u32 == 0x8007_0005 {
        "Access denied. Changing services requires running as administrator.".into()
    } else {
        format!("Service error: {e}")
    }
}

pub fn set_enabled(service_name: &str, enabled: bool) -> Result<(), String> {
    let scm = ScmHandle::open(SC_MANAGER_CONNECT).map_err(friendly)?;
    let svc = scm
        .open_service(service_name, SERVICE_CHANGE_CONFIG)
        .map_err(friendly)?;
    let start = if enabled { SERVICE_AUTO_START } else { SERVICE_DEMAND_START };
    unsafe {
        ChangeServiceConfigW(
            svc.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            start,
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }
    .map_err(friendly)
}

/// Ask a service to stop. Succeeds if it was already stopped.
pub fn stop(service_name: &str) -> Result<(), String> {
    let scm = ScmHandle::open(SC_MANAGER_CONNECT).map_err(friendly)?;
    let svc = scm
        .open_service(service_name, SERVICE_STOP | SERVICE_QUERY_STATUS)
        .map_err(friendly)?;
    let mut status = SERVICE_STATUS::default();
    unsafe {
        if QueryServiceStatus(svc.0, &mut status).is_ok() && status.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        ControlService(svc.0, SERVICE_CONTROL_STOP, &mut status).map_err(|e| {
            // ERROR_SERVICE_NOT_ACTIVE
            if e.code().0 as u32 == 0x8007_0426 {
                return String::new();
            }
            friendly(e)
        })
    }
    .or_else(|e| if e.is_empty() { Ok(()) } else { Err(e) })
}
