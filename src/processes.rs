//! Running processes grouped into "apps" (one group per executable), system memory,
//! and the Android-style force stop that kills an app and switches off everything
//! that would bring it back.

use crate::model::{is_windows_path, Source, StartupItem};
use crate::sources;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Clone, Debug)]
pub struct ProcInfo {
    pub pid: u32,
    pub parent: Option<u32>,
    pub name: String,
    pub exe: Option<PathBuf>,
    pub memory: u64,
    pub cpu: f32,
}

#[derive(Clone, Debug)]
pub struct AppGroup {
    /// Lower-cased exe path (or name when the path is unknown).
    pub key: String,
    pub name: String,
    pub exe: Option<PathBuf>,
    pub pids: Vec<u32>,
    pub memory: u64,
    pub cpu: f32,
    pub is_windows: bool,
    pub protected: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub total_memory: u64,
    pub used_memory: u64,
    pub available_memory: u64,
    pub process_count: usize,
    pub groups: Vec<AppGroup>,
    pub procs: Vec<ProcInfo>,
}

/// Processes Windows cannot live without. Killing them blue-screens or logs out.
const PROTECTED: &[&str] = &[
    "system", "registry", "memory compression", "secure system", "smss.exe", "csrss.exe",
    "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "svchost.exe", "dwm.exe",
    "fontdrvhost.exe", "sihost.exe", "lsaiso.exe", "msmpeng.exe",
];

pub fn is_protected(name: &str) -> bool {
    let n = name.to_lowercase();
    PROTECTED.contains(&n.as_str())
}

pub struct Monitor {
    sys: System,
}

impl Monitor {
    pub fn new() -> Self {
        Self { sys: System::new() }
    }

    pub fn snapshot(&mut self) -> Snapshot {
        self.sys.refresh_memory();
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_memory()
                .with_cpu()
                .with_exe(UpdateKind::OnlyIfNotSet),
        );

        let self_pid = std::process::id();
        let mut procs: Vec<ProcInfo> = self
            .sys
            .processes()
            .iter()
            .map(|(pid, p)| ProcInfo {
                pid: pid.as_u32(),
                parent: p.parent().map(|p| p.as_u32()),
                name: p.name().to_string_lossy().to_string(),
                exe: p.exe().map(Path::to_path_buf),
                memory: p.memory(),
                cpu: p.cpu_usage(),
            })
            .collect();
        procs.sort_by_key(|p| p.pid);

        let mut groups: HashMap<String, AppGroup> = HashMap::new();
        for p in &procs {
            if p.pid == 0 || p.pid == self_pid {
                continue;
            }
            let key = p
                .exe
                .as_ref()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_else(|| p.name.to_lowercase());
            let g = groups.entry(key.clone()).or_insert_with(|| AppGroup {
                key,
                name: p.name.clone(),
                exe: p.exe.clone(),
                pids: Vec::new(),
                memory: 0,
                cpu: 0.0,
                is_windows: p.exe.as_deref().map(is_windows_path).unwrap_or(true),
                protected: is_protected(&p.name),
            });
            g.pids.push(p.pid);
            g.memory += p.memory;
            g.cpu += p.cpu;
        }
        let mut groups: Vec<AppGroup> = groups.into_values().collect();
        groups.sort_by(|a, b| b.memory.cmp(&a.memory));

        Snapshot {
            total_memory: self.sys.total_memory(),
            used_memory: self.sys.used_memory(),
            available_memory: self.sys.available_memory(),
            process_count: procs.len(),
            groups,
            procs,
        }
    }
}

/// All pids in `roots` plus every descendant that still belongs to the same app:
/// same executable, or an executable inside `folder`. Descendants from elsewhere are
/// left alone, so force-stopping a launcher such as Explorer or a terminal does not
/// take down every program it ever started.
pub fn with_descendants(snap: &Snapshot, roots: &[u32], exe: Option<&Path>, folder: Option<&Path>) -> Vec<u32> {
    let exe_l = exe.map(|e| e.to_string_lossy().to_lowercase());
    let same_app = |pid: u32| -> bool {
        let Some(p) = snap.procs.iter().find(|p| p.pid == pid) else { return false };
        let Some(pe) = &p.exe else { return false };
        if exe_l.as_deref() == Some(pe.to_string_lossy().to_lowercase().as_str()) {
            return true;
        }
        folder.map(|f| path_under(pe, f)).unwrap_or(false)
    };
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in &snap.procs {
        if let Some(pp) = p.parent {
            children.entry(pp).or_default().push(p.pid);
        }
    }
    let mut seen: HashSet<u32> = HashSet::new();
    let mut stack: Vec<u32> = roots.to_vec();
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied().filter(|&k| same_app(k)));
        }
    }
    let mut v: Vec<u32> = seen.into_iter().collect();
    v.sort_unstable();
    v
}

pub fn kill_pid(pid: u32) -> Result<(), String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    if pid == std::process::id() {
        return Err("Refusing to terminate this app".into());
    }
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, false, pid).map_err(|e| describe(e, pid))?;
        let r = TerminateProcess(h, 1).map_err(|e| describe(e, pid));
        let _ = CloseHandle(h);
        r
    }
}

fn describe(e: windows::core::Error, pid: u32) -> String {
    match e.code().0 as u32 {
        0x8007_0005 => format!("PID {pid}: access denied (run as administrator to end system or other-user processes)"),
        0x8007_0057 => format!("PID {pid}: process already exited"),
        _ => format!("PID {pid}: {e}"),
    }
}

#[link(name = "ntdll")]
extern "system" {
    fn NtSuspendProcess(process: windows::Win32::Foundation::HANDLE) -> i32;
    fn NtResumeProcess(process: windows::Win32::Foundation::HANDLE) -> i32;
}

/// Freeze (`suspend = true`) or thaw every thread of a process.
pub fn set_suspended(pid: u32, suspend: bool) -> Result<(), String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SUSPEND_RESUME};
    if pid == std::process::id() {
        return Err("Refusing to suspend this app".into());
    }
    unsafe {
        let h = OpenProcess(PROCESS_SUSPEND_RESUME, false, pid).map_err(|e| describe(e, pid))?;
        let status = if suspend { NtSuspendProcess(h) } else { NtResumeProcess(h) };
        let _ = CloseHandle(h);
        if status < 0 {
            return Err(format!("PID {pid}: could not {} (status 0x{:08X})", if suspend { "suspend" } else { "resume" }, status as u32));
        }
    }
    Ok(())
}

#[derive(Debug, Default, Clone)]
pub struct Report {
    pub killed: usize,
    /// The startup entries that were switched off (for history and the blocklist).
    pub disabled_items: Vec<StartupItem>,
    pub disabled: Vec<String>,
    pub stopped_services: Vec<String>,
    pub errors: Vec<String>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!("Ended {} process(es)", self.killed);
        if !self.disabled.is_empty() {
            s.push_str(&format!(", disabled {} startup entr{}", self.disabled.len(), if self.disabled.len() == 1 { "y" } else { "ies" }));
        }
        if !self.stopped_services.is_empty() {
            s.push_str(&format!(", stopped {} service(s)", self.stopped_services.len()));
        }
        if !self.errors.is_empty() {
            s.push_str(&format!(". {} problem(s): {}", self.errors.len(), self.errors.join("; ")));
        }
        s
    }
}

/// Kill every process in the group and its children. Protected system processes are
/// refused up front.
pub fn force_stop(snap: &Snapshot, group: &AppGroup) -> Report {
    let mut report = Report::default();
    if group.protected {
        report.errors.push(format!("{} is a critical Windows process and will not be ended.", group.name));
        return report;
    }
    let folder = group.exe.as_deref().and_then(app_folder);
    for pid in with_descendants(snap, &group.pids, group.exe.as_deref(), folder.as_deref()) {
        match kill_pid(pid) {
            Ok(()) => report.killed += 1,
            Err(e) => report.errors.push(e),
        }
    }
    report
}

/// The install folder an app lives in, unless that folder is too generic to be
/// meaningful (Windows itself, the root of Program Files, a drive root, ...).
pub fn app_folder(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    if is_windows_path(dir) {
        return None;
    }
    let lower = dir.to_string_lossy().to_lowercase().trim_end_matches('\\').to_string();
    let generic = [
        std::env::var("ProgramFiles").ok(),
        std::env::var("ProgramFiles(x86)").ok(),
        std::env::var("ProgramData").ok(),
        std::env::var("LOCALAPPDATA").ok(),
        std::env::var("APPDATA").ok(),
        std::env::var("USERPROFILE").ok(),
        std::env::var("LOCALAPPDATA").ok().map(|l| format!("{l}\\Programs")),
        std::env::var("LOCALAPPDATA").ok().map(|l| format!("{l}\\Microsoft\\WindowsApps")),
    ];
    for g in generic.into_iter().flatten() {
        if g.to_lowercase().trim_end_matches('\\') == lower {
            return None;
        }
    }
    if dir.parent().is_none() {
        return None;
    }
    Some(dir.to_path_buf())
}

fn path_under(p: &Path, dir: &Path) -> bool {
    let p = p.to_string_lossy().to_lowercase();
    let d = dir.to_string_lossy().to_lowercase();
    p.starts_with(&d) && p[d.len()..].starts_with('\\')
}

/// Startup entries that belong to the app at `exe`: same executable, or anything
/// living in the app's install folder.
pub fn related_to_exe<'a>(exe: &Path, items: &'a [StartupItem]) -> Vec<&'a StartupItem> {
    let folder = app_folder(exe);
    let exe_l = exe.to_string_lossy().to_lowercase();
    items
        .iter()
        .filter(|it| {
            let Some(p) = &it.exe_path else { return false };
            if p.to_string_lossy().to_lowercase() == exe_l {
                return true;
            }
            folder.as_deref().map(|f| path_under(p, f)).unwrap_or(false)
        })
        .collect()
}

pub fn related_startup_items<'a>(group: &AppGroup, items: &'a [StartupItem]) -> Vec<&'a StartupItem> {
    match &group.exe {
        Some(exe) => related_to_exe(exe, items),
        None => Vec::new(),
    }
}

/// Android-style "Force stop": end the app's processes (plus any sibling processes
/// from the same install folder), stop its services and set them to manual, and
/// disable every startup entry that would relaunch it.
pub fn force_stop_and_disable(snap: &Snapshot, group: &AppGroup, items: &[StartupItem]) -> Report {
    let mut report = Report::default();
    if group.protected {
        report.errors.push(format!("{} is a critical Windows process and will not be ended.", group.name));
        return report;
    }

    // 1. Startup entries and services first, so nothing respawns while we kill.
    for it in related_startup_items(group, items) {
        if it.is_windows && it.source != Source::Service {
            continue;
        }
        if it.source == Source::Service {
            match sources::services::stop(&it.location) {
                Ok(()) => report.stopped_services.push(it.name.clone()),
                Err(e) => report.errors.push(format!("{}: {e}", it.name)),
            }
        }
        if it.enabled && it.can_toggle {
            match sources::set_enabled(it, false) {
                Ok(()) => {
                    report.disabled.push(it.name.clone());
                    report.disabled_items.push(it.clone());
                }
                Err(e) => report.errors.push(format!("{}: {e}", it.name)),
            }
        }
    }

    // 2. Processes: the group, siblings from the same folder, and all descendants.
    let folder = group.exe.as_deref().and_then(app_folder);
    let mut roots: Vec<u32> = group.pids.clone();
    if let Some(folder) = &folder {
        for p in &snap.procs {
            if p.pid == std::process::id() || is_protected(&p.name) {
                continue;
            }
            if p.exe.as_deref().map(|e| path_under(e, folder)).unwrap_or(false) {
                roots.push(p.pid);
            }
        }
    }
    for pid in with_descendants(snap, &roots, group.exe.as_deref(), folder.as_deref()) {
        if let Some(p) = snap.procs.iter().find(|p| p.pid == pid) {
            if is_protected(&p.name) {
                continue;
            }
        }
        match kill_pid(pid) {
            Ok(()) => report.killed += 1,
            Err(e) => report.errors.push(e),
        }
    }
    report
}

pub fn fmt_bytes(b: u64) -> String {
    const KB: f64 = 1024.0;
    let b = b as f64;
    if b >= KB * KB * KB {
        format!("{:.2} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{b:.0} B")
    }
}

#[cfg(test)]
mod tests {
    use super::{kill_pid, set_suspended};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    /// A harmless child process that runs for roughly `count - 1` seconds.
    fn ping(count: u32) -> Child {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("ping")
            .args(["-n", &count.to_string(), "127.0.0.1"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("ping should start")
    }

    fn exits_within(child: &mut Child, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn suspend_freezes_and_resume_thaws() {
        let mut child = ping(2); // finishes in about a second if left alone
        set_suspended(child.id(), true).unwrap();
        assert!(!exits_within(&mut child, Duration::from_millis(2500)), "a suspended process must not finish");
        set_suspended(child.id(), false).unwrap();
        assert!(exits_within(&mut child, Duration::from_secs(8)), "a resumed process must run to the end");
    }

    #[test]
    fn kill_ends_a_process() {
        let mut child = ping(60);
        kill_pid(child.id()).unwrap();
        assert!(exits_within(&mut child, Duration::from_secs(3)));
    }
}
