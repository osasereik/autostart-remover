use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub fn is_elevated() -> bool {
    unsafe { IsUserAnAdmin().as_bool() }
}

/// Start a new elevated copy of this executable. Returns true if the UAC prompt
/// was accepted and the new process launched; the caller should then exit.
pub fn relaunch_as_admin() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe = HSTRING::from(exe.as_os_str());
    // "--wait" makes the new copy wait for this one to release the single-instance lock.
    let h = unsafe { ShellExecuteW(None, w!("runas"), PCWSTR(exe.as_ptr()), w!("--wait"), PCWSTR::null(), SW_SHOWNORMAL) };
    // Per the docs, values > 32 mean success.
    (h.0 as usize) > 32
}

/// Open a file, folder, URL or document with its default handler.
pub fn shell_open(target: &str, args: Option<&str>) {
    let t = HSTRING::from(target);
    let a = args.map(HSTRING::from);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(t.as_ptr()),
            a.as_ref().map(|a| PCWSTR(a.as_ptr())).unwrap_or(PCWSTR::null()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Open Explorer with the given file selected.
pub fn reveal_in_explorer(path: &std::path::Path) {
    let arg = format!("/select,\"{}\"", path.display());
    shell_open("explorer.exe", Some(&arg));
}

/// Open Registry Editor at the given key (e.g. `HKCU\Software\...`).
pub fn open_regedit_at(key: &str) {
    use winreg::enums::*;
    use winreg::RegKey;
    let full = key
        .replacen("HKCU", "HKEY_CURRENT_USER", 1)
        .replacen("HKLM", "HKEY_LOCAL_MACHINE", 1);
    if let Ok((k, _)) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Applets\Regedit")
    {
        let _ = k.set_value("LastKey", &format!("Computer\\{full}"));
    }
    shell_open("regedit.exe", None);
}
