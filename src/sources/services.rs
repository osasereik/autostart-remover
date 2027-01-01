//! Windows services. "Enabled" means start type Automatic; disabling sets it to
//! Manual, which keeps the service usable on demand but stops it launching at boot.

use crate::model::{exe_from_command, expand_env, is_windows_path, Scope, Source, StartupItem};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW,
    EnumServicesStatusExW, QueryServiceStatus, StartServiceW, ENUM_SERVICE_STATUS_PROCESSW, ENUM_SERVICE_TYPE,
    SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE,
    SERVICE_AUTO_START, SERVICE_CHANGE_CONFIG, SERVICE_CONTROL_STOP, SERVICE_DEMAND_START, SERVICE_ERROR,
    SERVICE_NO_CHANGE, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_STATUS, SERVICE_STOP,
    SERVICE_STOPPED, SERVICE_WIN32,
};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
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
        // 0x1 kernel driver, 0x2 file-system driver, 0x8 recognizer driver.
        if svc_type & 0xF0 == 0 {
            if svc_type & 0x0B != 0 {
                if let Some(d) = driver_item(&name, &key) {
                    out.push(d);
                }
            }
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
        let defender = is_defender(&name, &command);
        let mut details = format!("{start_label}, {running} · Service name: {name}");
        if defender {
            details.push_str(
                "\nProtected by Microsoft Defender Tamper Protection: this cannot be changed here, by design, even as administrator. Turn Tamper Protection off in Windows Security (Virus & threat protection > Manage settings) first, or install another antivirus so Windows moves Defender into passive mode.",
            );
        }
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
            can_toggle: !defender,
            can_delete: false,
            is_windows,
            reg_value: None,
            suspicious: false,
            details,
        });
    }
    Ok(out)
}

/// A driver that loads at boot (start type 0 boot, 1 system, 2 automatic). Shown for
/// information only: disabling the wrong driver can stop Windows from booting.
fn driver_item(name: &str, key: &RegKey) -> Option<StartupItem> {
    let start: u32 = key.get_value("Start").unwrap_or(3);
    if start > 2 {
        return None;
    }
    let image: String = key.get_value("ImagePath").unwrap_or_default();
    let command = if image.trim().is_empty() {
        expand_env(&format!(r"%SystemRoot%\System32\drivers\{name}.sys"))
    } else {
        expand_env(&image)
    };
    let exe_path = exe_from_command(&command);
    let (company, description) = exe_path
        .as_deref()
        .map(crate::fileinfo::version_strings)
        .unwrap_or_default();
    let display = key
        .get_value::<String, _>("DisplayName")
        .ok()
        .map(|d| resolve_indirect(&d))
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| if description.is_empty() { name.to_string() } else { description.clone() });
    let when = match start {
        0 => "Boot start (loaded by the boot loader)",
        1 => "System start (loaded during kernel initialisation)",
        _ => "Automatic start",
    };
    // Third-party drivers live in the Windows folder too, so the folder says nothing.
    // Drivers that ship with Windows are owned by a named INF (arcsas.inf), while
    // ones installed later are owned by an oemNN.inf or by nothing at all.
    let owners: Vec<String> = key.get_value("Owners").unwrap_or_default();
    let inbox = owners.iter().any(|o| {
        let o = o.trim().to_lowercase();
        !o.is_empty() && !(o.starts_with("oem") && o[3..].trim_end_matches(".inf").chars().all(|c| c.is_ascii_digit()))
    });
    let is_windows = inbox || company.is_empty() || company.to_lowercase().contains("microsoft");
    let mut details = format!("{when} driver · Service name: {name}");
    if !company.is_empty() {
        details.push_str(&format!(" · {company}"));
    }
    details.push_str("\nDrivers are listed for information. Disabling one here is not offered because the wrong choice can leave Windows unable to boot; uninstall the owning program or use Device Manager instead.");
    Some(StartupItem {
        id: format!("drv|{name}"),
        name: display,
        command,
        exe_path,
        source: Source::Driver,
        scope: Scope::AllUsers,
        location: name.to_string(),
        enabled: true,
        can_toggle: false,
        can_delete: false,
        is_windows,
        details,
        reg_value: None,
        suspicious: false,
    })
}

/// True for Microsoft Defender's own services, which Tamper Protection guards. These
/// cannot be reconfigured through the Service Control Manager or the registry, even by
/// an administrator, so the UI locks them rather than failing on click.
fn is_defender(name: &str, command: &str) -> bool {
    const NAMES: &[&str] = &[
        "windefend",            // Microsoft Defender Antivirus Service
        "wdnissvc",             // Defender Antivirus Network Inspection Service
        "wdboot",
        "wdfilter",
        "wdnisdrv",
        "sense",                // Defender for Endpoint
        "mdcoresvc",            // Microsoft Defender Core Service
        "webthreatdefsvc",
        "webthreatdefusersvc",
    ];
    let n = name.to_lowercase();
    NAMES.iter().any(|d| n == *d || n.starts_with(&format!("{d}_")))
        || command.to_lowercase().contains(r"\windows defender\")
}

/// Resolve `@C:\path\file.dll,-123` resource strings to text when possible.
/// Results are cached for the life of the process: loading string resources is slow
/// and the watcher rescans every couple of minutes.
fn resolve_indirect(s: &str) -> String {
    if !s.starts_with('@') {
        return s.to_string();
    }
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(s).cloned()) {
        return hit;
    }
    let resolved = resolve_indirect_uncached(s);
    if let Ok(mut c) = cache.lock() {
        c.insert(s.to_string(), resolved.clone());
    }
    resolved
}

fn resolve_indirect_uncached(s: &str) -> String {
    use windows::Win32::UI::Shell::SHLoadIndirectString;
    let expanded = expand_env(s);
    // Driver-package strings look like `@oem45.inf,%Key%;Fallback text`. The fallback
    // is right there, and asking the shell to parse the INF is very slow.
    if let Some((_, fallback)) = expanded.rsplit_once(';') {
        if !fallback.trim().is_empty() {
            return fallback.trim().to_string();
        }
    }
    let src = HSTRING::from(expanded.as_str());
    let mut buf = [0u16; 1024];
    let ok = unsafe { SHLoadIndirectString(PCWSTR(src.as_ptr()), &mut buf, None) }.is_ok();
    if ok {
        let out = crate::sources::startup_folder::wide_to_string(&buf);
        if !out.is_empty() {
            return out;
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

fn is_access_denied(e: &windows::core::Error) -> bool {
    e.code().0 as u32 == 0x8007_0005
}

fn friendly(e: windows::core::Error) -> String {
    if is_access_denied(&e) {
        if crate::elevation::is_elevated() {
            "Access denied even as administrator: Windows protects this service (typical for Store-packaged apps, Defender and some drivers). Change it from the app's own settings or uninstall the app.".into()
        } else {
            "Access denied. Changing services requires running as administrator.".into()
        }
    } else {
        format!("Service error: {e}")
    }
}

pub fn set_enabled(service_name: &str, enabled: bool) -> Result<(), String> {
    if is_defender(service_name, "") {
        return Err("Microsoft Defender is guarded by Tamper Protection and cannot be changed here, by design. Turn Tamper Protection off in Windows Security (Virus & threat protection > Manage settings) first, or install another antivirus so Windows moves Defender into passive mode.".into());
    }
    match set_enabled_scm(service_name, enabled) {
        Ok(()) => Ok(()),
        // Some services (Store-packaged apps) refuse SCM config changes even for
        // administrators. Writing the Start value directly usually still works and
        // takes effect at the next boot, which is all autostart needs.
        Err(e) if is_access_denied(&e) => set_enabled_registry(service_name, enabled).map_err(|_| friendly(e)),
        Err(e) => Err(friendly(e)),
    }
}

fn set_enabled_registry(service_name: &str, enabled: bool) -> std::io::Result<()> {
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(format!(r"{SERVICES_KEY}\{service_name}"), KEY_SET_VALUE | KEY_WOW64_64KEY)?;
    key.set_value("Start", &(if enabled { 2u32 } else { 3u32 }))
}

fn set_enabled_scm(service_name: &str, enabled: bool) -> windows::core::Result<()> {
    let scm = ScmHandle::open(SC_MANAGER_CONNECT)?;
    let svc = scm.open_service(service_name, SERVICE_CHANGE_CONFIG)?;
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

/// Start a service now. Succeeds if it is already running.
pub fn start(service_name: &str) -> Result<(), String> {
    let scm = ScmHandle::open(SC_MANAGER_CONNECT).map_err(friendly)?;
    let svc = scm
        .open_service(service_name, SERVICE_START | SERVICE_QUERY_STATUS)
        .map_err(friendly)?;
    match unsafe { StartServiceW(svc.0, None) } {
        Ok(()) => Ok(()),
        // ERROR_SERVICE_ALREADY_RUNNING
        Err(e) if e.code().0 as u32 == 0x8007_0420 => Ok(()),
        // ERROR_SERVICE_DISABLED
        Err(e) if e.code().0 as u32 == 0x8007_0422 => {
            Err("The service is set to Disabled. Enable it first, then start it.".into())
        }
        Err(e) => Err(friendly(e)),
    }
}

#[derive(Clone, Debug)]
pub struct RunningService {
    pub name: String,
    pub display: String,
}

/// Running services grouped by the process that hosts them. This is what tells you
/// which services live inside each svchost.exe.
pub fn running_by_pid() -> HashMap<u32, Vec<RunningService>> {
    let mut map: HashMap<u32, Vec<RunningService>> = HashMap::new();
    let Ok(scm) = ScmHandle::open(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE) else { return map };
    unsafe {
        let mut needed = 0u32;
        let mut count = 0u32;
        let _ = EnumServicesStatusExW(
            scm.0,
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32,
            SERVICE_ACTIVE,
            None,
            &mut needed,
            &mut count,
            None,
            PCWSTR::null(),
        );
        if needed == 0 {
            return map;
        }
        // u64 backing store keeps the returned structs correctly aligned.
        let mut buf = vec![0u64; (needed as usize + 4096) / 8 + 1];
        let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8);
        if EnumServicesStatusExW(
            scm.0,
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32,
            SERVICE_ACTIVE,
            Some(bytes),
            &mut needed,
            &mut count,
            None,
            PCWSTR::null(),
        )
        .is_err()
        {
            return map;
        }
        let entries = std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, count as usize);
        for e in entries {
            let pid = e.ServiceStatusProcess.dwProcessId;
            if pid == 0 {
                continue;
            }
            map.entry(pid).or_default().push(RunningService {
                name: e.lpServiceName.to_string().unwrap_or_default(),
                display: e.lpDisplayName.to_string().unwrap_or_default(),
            });
        }
    }
    for v in map.values_mut() {
        v.sort_by(|a, b| a.display.to_lowercase().cmp(&b.display.to_lowercase()));
    }
    map
}
