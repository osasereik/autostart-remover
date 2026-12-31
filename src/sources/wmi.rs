//! Permanent WMI event subscriptions. A consumer here runs a command or script when
//! its event fires (commonly "a few minutes after boot"), with no file in any
//! startup folder and no registry Run entry. Legitimate uses are rare.

use crate::model::{exe_from_command, Scope, Source, StartupItem};
use windows::core::{w, BSTR, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
};

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;

pub fn scan() -> Result<Vec<StartupItem>, String> {
    unsafe {
        let must_uninit = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let r = scan_inner();
        if must_uninit {
            CoUninitialize();
        }
        r.map_err(|e| format!("{e}"))
    }
}

unsafe fn scan_inner() -> windows::core::Result<Vec<StartupItem>> {
    let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
    let services: IWbemServices = locator.ConnectServer(
        &BSTR::from(r"ROOT\subscription"),
        &BSTR::new(),
        &BSTR::new(),
        &BSTR::new(),
        0,
        &BSTR::new(),
        None,
    )?;
    CoSetProxyBlanket(
        &services,
        RPC_C_AUTHN_WINNT,
        RPC_C_AUTHZ_NONE,
        PCWSTR::null(),
        RPC_C_AUTHN_LEVEL_CALL,
        RPC_C_IMP_LEVEL_IMPERSONATE,
        None,
        EOAC_NONE,
    )?;

    let mut out = Vec::new();
    for (class, command_prop, kind) in [
        ("CommandLineEventConsumer", w!("CommandLineTemplate"), "runs a command"),
        ("ActiveScriptEventConsumer", w!("ScriptText"), "runs a script"),
    ] {
        let Ok(rows) = services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(format!("SELECT * FROM {class}")),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        ) else {
            continue;
        };
        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            let hr = rows.Next(WBEM_INFINITE, &mut objs, &mut returned);
            if hr.is_err() || returned == 0 {
                break;
            }
            let Some(obj) = objs[0].take() else { break };
            let name = prop(&obj, w!("Name"));
            let mut command = prop(&obj, command_prop);
            if command.is_empty() {
                command = prop(&obj, w!("ExecutablePath"));
            }
            if command.is_empty() {
                command = prop(&obj, w!("ScriptFileName"));
            }
            // The built-in SCM event log consumer ships with Windows.
            let is_windows = name == "SCM Event Log Consumer";
            let one_line = command.replace(['\r', '\n'], " ");
            out.push(StartupItem {
                id: format!("wmi|{class}|{name}"),
                name: if name.is_empty() { class.to_string() } else { name.clone() },
                exe_path: exe_from_command(&one_line),
                command: one_line,
                source: Source::Wmi,
                scope: Scope::AllUsers,
                location: format!("ROOT\\subscription:{class}.Name=\"{name}\""),
                enabled: true,
                can_toggle: false,
                can_delete: false,
                is_windows,
                details: format!("Permanent WMI event consumer that {kind} when its event filter fires. Legitimate software rarely uses this; it is a known malware persistence trick. Inspect or remove it with the WMI tools (for example Autoruns or the Remove-CimInstance PowerShell cmdlet)."),
                reg_value: None,
                suspicious: !is_windows,
            });
        }
    }
    Ok(out)
}

unsafe fn prop(obj: &IWbemClassObject, name: PCWSTR) -> String {
    let mut v = VARIANT::default();
    if obj.Get(name, 0, &mut v, None, None).is_err() {
        return String::new();
    }
    let inner = &v.Anonymous.Anonymous;
    if inner.vt != VT_BSTR {
        return String::new();
    }
    let b: &BSTR = &inner.Anonymous.bstrVal;
    String::from_utf16_lossy(b)
}
