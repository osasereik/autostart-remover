//! Shortcuts in the per-user and all-users Startup folders.

use crate::model::{exe_from_command, is_windows_path, Scope, Source, StartupItem};
use crate::sources::approved;
use std::path::{Path, PathBuf};

pub fn folders() -> Vec<(Scope, PathBuf)> {
    let mut v = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        v.push((
            Scope::CurrentUser,
            PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup"),
        ));
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        v.push((
            Scope::AllUsers,
            PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs\StartUp"),
        ));
    }
    v
}

pub fn scan() -> Vec<StartupItem> {
    let mut out = Vec::new();
    for (scope, dir) in folders() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().to_string();
            if file_name.eq_ignore_ascii_case("desktop.ini") || path.is_dir() {
                continue;
            }
            let (command, exe_path) = match resolve_shortcut(&path) {
                Some((target, args)) => {
                    let cmd = if args.is_empty() { format!("\"{target}\"") } else { format!("\"{target}\" {args}") };
                    (cmd, Some(PathBuf::from(target)))
                }
                None => (path.to_string_lossy().to_string(), Some(path.clone())),
            };
            let enabled = approved::is_enabled(scope, Source::StartupFolder, false, &file_name);
            let display = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| file_name.clone());
            let is_windows = exe_path.as_deref().map(is_windows_path).unwrap_or(false);
            out.push(StartupItem {
                id: format!("folder|{}", path.display()),
                // StartupApproved keys the entry by its file name (with extension).
                name: file_name,
                command,
                exe_path: exe_path.or_else(|| exe_from_command(&display)),
                source: Source::StartupFolder,
                scope,
                location: dir.to_string_lossy().to_string(),
                enabled,
                can_toggle: true,
                can_delete: true,
                is_windows,
                reg_value: None,
                suspicious: false,
                details: format!("Shortcut: {display}"),
            });
        }
    }
    out
}

pub fn delete(item: &StartupItem) -> Result<(), String> {
    let path = Path::new(&item.location).join(&item.name);
    std::fs::remove_file(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            "Access denied. Deleting from the all-users Startup folder requires administrator rights.".to_string()
        } else {
            format!("Could not delete {}: {e}", path.display())
        }
    })
}

/// Resolve a `.lnk` file to (target, arguments) via IShellLink.
fn resolve_shortcut(path: &Path) -> Option<(String, String)> {
    if !path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("lnk"))
        .unwrap_or(false)
    {
        return None;
    }
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};

    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let inited = hr.is_ok();
        let result = (|| -> windows::core::Result<(String, String)> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let pf: IPersistFile = link.cast()?;
            pf.Load(&HSTRING::from(path.as_os_str()), STGM_READ)?;
            let mut buf = [0u16; 1024];
            link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
            let target = wide_to_string(&buf);
            let mut args = [0u16; 1024];
            link.GetArguments(&mut args)?;
            Ok((crate::model::expand_env(&target), wide_to_string(&args)))
        })();
        if inited {
            CoUninitialize();
        }
        result.ok().filter(|(t, _)| !t.is_empty())
    }
}

pub fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}
