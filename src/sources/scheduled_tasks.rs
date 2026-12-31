//! Scheduled tasks with a logon or boot trigger. These are the startup items Task
//! Manager never shows.

use crate::model::{exe_from_command, expand_env, Scope, Source, StartupItem};
use windows::core::{Interface, BSTR};
use windows::Win32::Foundation::{VARIANT_BOOL, VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::TaskScheduler::{
    IExecAction, ILogonTrigger, IRegisteredTask, ITaskFolder, ITaskService, TaskScheduler, TASK_ACTION_EXEC,
    TASK_CREATE_OR_UPDATE, TASK_ENUM_HIDDEN, TASK_LOGON_INTERACTIVE_TOKEN, TASK_RUNLEVEL_HIGHEST,
    TASK_RUNLEVEL_LUA, TASK_TRIGGER_BOOT, TASK_TRIGGER_LOGON,
};
use windows::Win32::System::Variant::VARIANT;

/// Run `f` with COM initialised on this thread.
fn with_com<T>(f: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // S_OK / S_FALSE: we must balance with CoUninitialize. RPC_E_CHANGED_MODE: COM is
        // already up in another mode; just use it.
        let must_uninit = hr.is_ok();
        let r = f();
        if must_uninit {
            CoUninitialize();
        }
        r
    }
}

fn connect() -> windows::core::Result<ITaskService> {
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let empty = VARIANT::default();
        service.Connect(&empty, &empty, &empty, &empty)?;
        Ok(service)
    }
}

pub fn scan() -> Result<Vec<StartupItem>, String> {
    with_com(|| {
        let service = connect()?;
        let root = unsafe { service.GetFolder(&BSTR::from("\\"))? };
        let mut out = Vec::new();
        walk(&root, &mut out);
        Ok(out)
    })
    .map_err(|e| format!("{e}"))
}

fn walk(folder: &ITaskFolder, out: &mut Vec<StartupItem>) {
    unsafe {
        if let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN.0) {
            let count = tasks.Count().unwrap_or(0);
            for i in 1..=count {
                let Ok(task) = tasks.get_Item(&VARIANT::from(i)) else { continue };
                if let Some(item) = inspect(&task) {
                    out.push(item);
                }
            }
        }
        if let Ok(folders) = folder.GetFolders(0) {
            let count = folders.Count().unwrap_or(0);
            for i in 1..=count {
                if let Ok(sub) = folders.get_Item(&VARIANT::from(i)) {
                    walk(&sub, out);
                }
            }
        }
    }
}

unsafe fn inspect(task: &IRegisteredTask) -> Option<StartupItem> {
    let path = bs(&task.Path().ok()?);
    let name = bs(&task.Name().ok()?);
    let def = task.Definition().ok()?;

    // Only tasks that fire at logon or boot count as startup items.
    let triggers = def.Triggers().ok()?;
    let mut tcount = 0;
    triggers.Count(&mut tcount).ok()?;
    let mut trigger_kinds = Vec::new();
    for i in 1..=tcount {
        let Ok(t) = triggers.get_Item(i) else { continue };
        let mut ty = Default::default();
        if t.Type(&mut ty).is_err() {
            continue;
        }
        let mut en: VARIANT_BOOL = VARIANT_TRUE;
        let _ = t.Enabled(&mut en);
        let label = match ty {
            TASK_TRIGGER_LOGON => "At logon",
            TASK_TRIGGER_BOOT => "At startup",
            _ => continue,
        };
        trigger_kinds.push(if en == VARIANT_FALSE { format!("{label} (trigger off)") } else { label.into() });
    }
    if trigger_kinds.is_empty() {
        return None;
    }

    // First exec action gives the command line.
    let mut command = String::new();
    if let Ok(actions) = def.Actions() {
        let mut acount = 0;
        let _ = actions.Count(&mut acount);
        for i in 1..=acount {
            let Ok(a) = actions.get_Item(i) else { continue };
            let mut ty = Default::default();
            if a.Type(&mut ty).is_err() || ty != TASK_ACTION_EXEC {
                continue;
            }
            let Ok(exec) = a.cast::<IExecAction>() else { continue };
            let mut p = BSTR::new();
            let mut args = BSTR::new();
            let _ = exec.Path(&mut p);
            let _ = exec.Arguments(&mut args);
            let p = expand_env(&bs(&p));
            let args = bs(&args);
            command = if args.is_empty() { format!("\"{p}\"") } else { format!("\"{p}\" {args}") };
            break;
        }
    }

    let mut description = BSTR::new();
    let mut author = BSTR::new();
    if let Ok(info) = def.RegistrationInfo() {
        let _ = info.Description(&mut description);
        let _ = info.Author(&mut author);
    }
    let enabled = task.Enabled().map(|b| b != VARIANT_FALSE).unwrap_or(true);
    let exe_path = exe_from_command(&command);
    let is_windows = path.to_lowercase().starts_with("\\microsoft\\");

    let mut details = trigger_kinds.join(", ");
    let author = bs(&author);
    if !author.is_empty() && !author.starts_with("$(") {
        details.push_str(&format!(" · Author: {author}"));
    }
    let description = bs(&description);
    if !description.is_empty() && !description.starts_with("$(") {
        details.push_str(&format!("\n{description}"));
    }

    Some(StartupItem {
        id: format!("task|{path}"),
        name,
        command,
        exe_path,
        source: Source::ScheduledTask,
        scope: Scope::AllUsers,
        can_delete: is_managed(&path),
        location: path,
        enabled,
        can_toggle: true,
        is_windows,
        reg_value: None,
        suspicious: false,
        details,
    })
}

pub fn set_enabled(task_path: &str, enabled: bool) -> Result<(), String> {
    with_com(|| unsafe {
        let service = connect()?;
        let (folder_path, name) = split_path(task_path);
        let folder = service.GetFolder(&BSTR::from(folder_path))?;
        let task = folder.GetTask(&BSTR::from(name))?;
        task.SetEnabled(if enabled { VARIANT_TRUE } else { VARIANT_FALSE })
    })
    .map_err(|e| {
        if e.code().0 as u32 == 0x8007_0005 {
            "Access denied. Changing this task requires running as administrator.".into()
        } else {
            format!("Task Scheduler error: {e}")
        }
    })
}

/// Folder that holds the tasks this app creates (delayed starts, its own autostart).
pub const MANAGED_FOLDER: &str = "AutostartManager";
/// Marker in a delayed task's description naming the entry it stands in for.
pub const DELAY_MARKER: &str = "[delay-of:";

pub fn is_managed(task_path: &str) -> bool {
    task_path
        .trim_start_matches('\\')
        .to_lowercase()
        .starts_with(&format!("{}\\", MANAGED_FOLDER.to_lowercase()))
}

/// For a delayed-start task, the id of the original startup entry.
pub fn delay_origin(item: &StartupItem) -> Option<String> {
    let start = item.details.find(DELAY_MARKER)? + DELAY_MARKER.len();
    let end = item.details[start..].find(']')? + start;
    Some(item.details[start..end].to_string())
}

pub struct NewTask<'a> {
    pub name: &'a str,
    pub exe: &'a str,
    pub args: &'a str,
    pub workdir: Option<&'a str>,
    /// Minutes to wait after logon before starting; 0 for none.
    pub delay_minutes: u32,
    /// Run elevated without a UAC prompt. Creating such a task needs admin rights.
    pub highest: bool,
    pub description: &'a str,
}

fn current_user() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    match std::env::var("USERDOMAIN") {
        Ok(d) if !d.is_empty() => format!("{d}\\{user}"),
        _ => user,
    }
}

fn task_error(e: windows::core::Error) -> String {
    if e.code().0 as u32 == 0x8007_0005 {
        "Access denied. This task change requires running as administrator.".into()
    } else {
        format!("Task Scheduler error: {e}")
    }
}

/// Register (or replace) an at-logon task for the current user under
/// `\AutostartManager`. Returns the full task path.
pub fn create_logon_task(t: &NewTask) -> Result<String, String> {
    with_com(|| unsafe {
        let service = connect()?;
        let root = service.GetFolder(&BSTR::from("\\"))?;
        let def = service.NewTask(0)?;

        let info = def.RegistrationInfo()?;
        info.SetDescription(&BSTR::from(t.description))?;
        info.SetAuthor(&BSTR::from("Autostart Manager"))?;

        let user = current_user();
        let principal = def.Principal()?;
        principal.SetUserId(&BSTR::from(user.as_str()))?;
        principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
        principal.SetRunLevel(if t.highest { TASK_RUNLEVEL_HIGHEST } else { TASK_RUNLEVEL_LUA })?;

        let settings = def.Settings()?;
        settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE)?;
        settings.SetStopIfGoingOnBatteries(VARIANT_FALSE)?;
        // PT0S = no time limit; the default would kill the app after 72 hours.
        settings.SetExecutionTimeLimit(&BSTR::from("PT0S"))?;

        let trigger = def.Triggers()?.Create(TASK_TRIGGER_LOGON)?;
        let logon: ILogonTrigger = trigger.cast()?;
        logon.SetUserId(&BSTR::from(user.as_str()))?;
        if t.delay_minutes > 0 {
            logon.SetDelay(&BSTR::from(format!("PT{}M", t.delay_minutes)))?;
        }

        let action = def.Actions()?.Create(TASK_ACTION_EXEC)?;
        let exec: IExecAction = action.cast()?;
        exec.SetPath(&BSTR::from(t.exe))?;
        if !t.args.is_empty() {
            exec.SetArguments(&BSTR::from(t.args))?;
        }
        if let Some(dir) = t.workdir {
            exec.SetWorkingDirectory(&BSTR::from(dir))?;
        }

        let rel = format!("{MANAGED_FOLDER}\\{}", t.name);
        let empty = VARIANT::default();
        root.RegisterTaskDefinition(
            &BSTR::from(rel.as_str()),
            &def,
            TASK_CREATE_OR_UPDATE.0,
            &empty,
            &empty,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &empty,
        )?;
        Ok(format!("\\{rel}"))
    })
    .map_err(task_error)
}

pub fn delete_task(task_path: &str) -> Result<(), String> {
    with_com(|| unsafe {
        let service = connect()?;
        let (folder_path, name) = split_path(task_path);
        let folder = service.GetFolder(&BSTR::from(folder_path))?;
        folder.DeleteTask(&BSTR::from(name), 0)
    })
    .map_err(task_error)
}

pub fn task_exists(task_path: &str) -> bool {
    with_com(|| unsafe {
        let service = connect()?;
        let (folder_path, name) = split_path(task_path);
        let folder = service.GetFolder(&BSTR::from(folder_path))?;
        folder.GetTask(&BSTR::from(name)).map(|_| ())
    })
    .is_ok()
}

fn bs(b: &BSTR) -> String {
    String::from_utf16_lossy(b)
}

fn split_path(path: &str) -> (&str, &str) {
    match path.rfind('\\') {
        Some(0) => ("\\", &path[1..]),
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("\\", path),
    }
}
