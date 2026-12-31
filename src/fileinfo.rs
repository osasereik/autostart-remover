//! Facts about an executable on disk: who published it, whether it is digitally
//! signed, and its icon. Gathered on a worker thread because signature checks and
//! icon extraction are slow enough to stutter the UI.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use windows::core::{w, HSTRING, PCWSTR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signature {
    /// Valid embedded Authenticode signature.
    Signed,
    /// Signed through a Windows security catalog (most files that ship with Windows).
    Catalog,
    /// Lives inside a Store package, which is signed as a whole.
    StorePackage,
    /// The file has a signature but it does not verify (tampered, expired root, ...).
    Invalid,
    Unsigned,
    /// The file does not exist.
    Missing,
}

impl Signature {
    pub fn label(self) -> &'static str {
        match self {
            Signature::Signed => "Signed",
            Signature::Catalog => "Signed (Windows catalog)",
            Signature::StorePackage => "Store package",
            Signature::Invalid => "Invalid signature",
            Signature::Unsigned => "Not signed",
            Signature::Missing => "File missing",
        }
    }

    /// Worth flagging to the user.
    pub fn needs_attention(self) -> bool {
        matches!(self, Signature::Invalid | Signature::Unsigned | Signature::Missing)
    }
}

#[derive(Clone, Debug)]
pub struct Icon {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct FileInfo {
    pub company: String,
    pub description: String,
    pub signature: Signature,
    pub icon: Option<Icon>,
}

/// Company name and file description from the version resource (cached per path).
pub fn version_strings(path: &Path) -> (String, String) {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (String, String)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(path).cloned()) {
        return hit;
    }
    let v = version_strings_uncached(path);
    if let Ok(mut c) = cache.lock() {
        c.insert(path.to_path_buf(), v.clone());
    }
    v
}

fn version_strings_uncached(path: &Path) -> (String, String) {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let wide = HSTRING::from(path.as_os_str());
    unsafe {
        let size = GetFileVersionInfoSizeW(&wide, None);
        if size == 0 {
            return Default::default();
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(&wide, None, size, data.as_mut_ptr() as *mut _).is_err() {
            return Default::default();
        }
        // Find the first language/codepage pair, falling back to US English Unicode.
        let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let mut langs: Vec<(u16, u16)> = Vec::new();
        if VerQueryValueW(data.as_ptr() as *const _, w!("\\VarFileInfo\\Translation"), &mut ptr, &mut len).as_bool()
            && !ptr.is_null()
            && len >= 4
        {
            let pairs = std::slice::from_raw_parts(ptr as *const u16, (len / 2) as usize);
            for p in pairs.chunks_exact(2) {
                langs.push((p[0], p[1]));
            }
        }
        langs.extend([(0x0409, 0x04B0), (0x0409, 0x04E4), (0x0000, 0x04B0)]);

        let query = |field: &str| -> String {
            for (lang, cp) in &langs {
                let sub = HSTRING::from(format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\{field}"));
                let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
                let mut n = 0u32;
                if VerQueryValueW(data.as_ptr() as *const _, &sub, &mut p, &mut n).as_bool() && !p.is_null() && n > 0 {
                    let s = std::slice::from_raw_parts(p as *const u16, n as usize);
                    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                    let text = String::from_utf16_lossy(&s[..end]).trim().to_string();
                    if !text.is_empty() {
                        return text;
                    }
                }
            }
            String::new()
        };
        (query("CompanyName"), query("FileDescription"))
    }
}

/// Check the file's Authenticode signature without going online.
pub fn signature(path: &Path) -> Signature {
    use windows::Win32::Foundation::{HANDLE, HWND};
    use windows::Win32::Security::WinTrust::{
        WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
        WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
        WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };
    if !path.exists() {
        return Signature::Missing;
    }
    let lower = path.to_string_lossy().to_lowercase();
    let wide = HSTRING::from(path.as_os_str());
    unsafe {
        let mut file = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(wide.as_ptr()),
            hFile: HANDLE::default(),
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
            dwStateAction: WTD_STATEACTION_VERIFY,
            dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
            ..Default::default()
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let status = WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _) as u32;
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        let _ = WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _);

        match status {
            0 => Signature::Signed,
            // TRUST_E_NOSIGNATURE and friends: no embedded signature. It may still be
            // covered by a catalog or by its Store package.
            0x800B_0100 | 0x800B_0003 | 0x800B_0001 => {
                if catalog_signed(path) {
                    Signature::Catalog
                } else if lower.contains("\\windowsapps\\") || lower.contains("\\systemapps\\") {
                    Signature::StorePackage
                } else {
                    Signature::Unsigned
                }
            }
            _ => Signature::Invalid,
        }
    }
}

/// Is the file's hash listed in one of the installed Windows security catalogs?
fn catalog_signed(path: &Path) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Security::Cryptography::Catalog::{
        CryptCATAdminAcquireContext2, CryptCATAdminCalcHashFromFileHandle2, CryptCATAdminEnumCatalogFromHash,
        CryptCATAdminReleaseCatalogContext, CryptCATAdminReleaseContext,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    const GENERIC_READ: u32 = 0x8000_0000;
    let wide = HSTRING::from(path.as_os_str());
    unsafe {
        let mut admin = 0isize;
        if CryptCATAdminAcquireContext2(&mut admin, None, w!("SHA256"), None, None).is_err() {
            return false;
        }
        let mut found = false;
        if let Ok(file) = CreateFileW(
            &wide,
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        ) {
            let mut len = 0u32;
            let _ = CryptCATAdminCalcHashFromFileHandle2(admin, file, &mut len, None, None);
            if len > 0 {
                let mut hash = vec![0u8; len as usize];
                if CryptCATAdminCalcHashFromFileHandle2(admin, file, &mut len, Some(hash.as_mut_ptr()), None).is_ok() {
                    let cat = CryptCATAdminEnumCatalogFromHash(admin, &hash[..len as usize], None, None);
                    if cat != 0 {
                        found = true;
                        let _ = CryptCATAdminReleaseCatalogContext(admin, cat, 0);
                    }
                }
            }
            let _ = CloseHandle(file);
        }
        let _ = CryptCATAdminReleaseContext(admin, 0);
        found
    }
}

/// The file's shell icon as RGBA pixels (32x32 on a standard display).
pub fn icon(path: &Path) -> Option<Icon> {
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS,
    };
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

    let wide = HSTRING::from(path.as_os_str());
    unsafe {
        let mut info = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            &wide,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let hicon = info.hIcon;
        let mut ii = ICONINFO::default();
        if GetIconInfo(hicon, &mut ii).is_err() {
            let _ = DestroyIcon(hicon);
            return None;
        }
        let mut result = None;
        if !ii.hbmColor.is_invalid() {
            let mut bm = BITMAP::default();
            GetObjectW(ii.hbmColor.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _));
            let (w, h) = (bm.bmWidth.max(0) as usize, bm.bmHeight.max(0) as usize);
            if w > 0 && h > 0 && w <= 256 && h <= 256 {
                let mut bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w as i32,
                        biHeight: -(h as i32), // top-down
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut px = vec![0u8; w * h * 4];
                let dc = GetDC(None);
                let lines = GetDIBits(dc, ii.hbmColor, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
                ReleaseDC(None, dc);
                if lines > 0 {
                    // BGRA -> RGBA. Old icons carry no alpha channel at all; treat
                    // those as fully opaque.
                    let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
                    for p in px.chunks_exact_mut(4) {
                        p.swap(0, 2);
                        if !has_alpha {
                            p[3] = 255;
                        }
                    }
                    result = Some(Icon { width: w, height: h, rgba: px });
                }
            }
        }
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor.into());
        }
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask.into());
        }
        let _ = DestroyIcon(hicon);
        result
    }
}

pub fn inspect(path: &Path) -> FileInfo {
    let sig = signature(path);
    if sig == Signature::Missing {
        return FileInfo { company: String::new(), description: String::new(), signature: sig, icon: None };
    }
    let (company, description) = version_strings(path);
    FileInfo { company, description, signature: sig, icon: icon(path) }
}

/// Background worker: send it paths, receive `(path, info)` as each finishes.
pub struct Worker {
    tx: Sender<PathBuf>,
    pub rx: Receiver<(PathBuf, FileInfo)>,
}

impl Worker {
    pub fn spawn(wake: impl Fn() + Send + 'static) -> Self {
        let (tx, job_rx) = channel::<PathBuf>();
        let (res_tx, rx) = channel();
        std::thread::spawn(move || {
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
            // SHGetFileInfo needs COM on this thread.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            let mut done = 0usize;
            loop {
                let path = match job_rx.try_recv() {
                    Ok(p) => p,
                    Err(TryRecvError::Empty) => {
                        // Queue drained: show what we have, then sleep until more arrives.
                        wake();
                        match job_rx.recv() {
                            Ok(p) => p,
                            Err(_) => break,
                        }
                    }
                    Err(TryRecvError::Disconnected) => break,
                };
                let info = inspect(&path);
                if res_tx.send((path, info)).is_err() {
                    break;
                }
                done += 1;
                // Repaint in small batches rather than once per file.
                if done % 8 == 0 {
                    wake();
                }
            }
        });
        Self { tx, rx }
    }

    pub fn request(&self, path: PathBuf) {
        let _ = self.tx.send(path);
    }
}
