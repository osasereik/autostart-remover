# Autostart Manager

A Windows desktop app, written in Rust, that shows **everything** that starts with
your PC and lets you control it, not just the handful of entries Task Manager lists.
It also watches for new startup entries in the background, keeps the ones you
switched off from coming back, and shows which apps are using your memory.

## Startup items

| Source | Where it comes from | Task Manager shows it? |
|---|---|---|
| Run / RunOnce keys | `HKCU` and `HKLM` `...\CurrentVersion\Run`, including 32-bit `Wow6432Node` | partly |
| Startup folders | per-user and all-users Start Menu `Startup` folders | yes |
| Store apps | startup tasks of packaged apps (Spotify, WhatsApp, Slack, ...) | yes |
| Scheduled tasks | every task with an *At logon* or *At startup* trigger | **no** |
| Services | services set to start automatically (and the manual/disabled ones) | **no** |
| Policy Run keys | `...\Policies\Explorer\Run` (set by admins, and by some malware) | **no** |
| Active Setup | per-user first-logon commands under `Active Setup\Installed Components` | **no** |
| System hooks | Winlogon `Shell` / `Userinit`, `AppInit_DLLs`, Image File Execution `Debugger` redirects, browser helper objects | **no** |
| WMI subscriptions | permanent WMI event consumers that run a command or script | **no** |
| Drivers | kernel drivers loaded at boot (listed for information, read-only) | **no** |

What you can do with an entry:

- **Enable / disable** it. Run-key and startup-folder entries use the same
  `StartupApproved` registry values as Task Manager, so the two always agree.
  Disabling a service sets it to *Manual* (not *Disabled*) so the app can still
  start it on demand.
- **Delay start**: instead of launching at sign-in, the entry is started by a
  scheduled task a few minutes later (the delay is set in Settings). "Remove delay"
  puts it back.
- **Delete** it. The registry value or shortcut is backed up first, so a delete can
  be undone.
- **Disable all entries from this app**: switches off every entry, task and service
  that points into the same install folder.
- **Start / stop** a service.
- Select several rows with Ctrl or Shift click to enable, disable or delete them
  together.

Each entry shows its **publisher**, its app icon and whether the file is **signed**.
Tick **Needs attention only** to see just the entries that are unsigned, have a
broken signature, point at a file that no longer exists, or sit in a location
legitimate software rarely uses.

Microsoft and Windows components are hidden by default. Tick **Show Windows /
Microsoft items** to see them, but be careful: turning off Windows services or
tasks can break features. Click any column header to sort; click again to reverse.

Microsoft Defender's services are shown but locked. Defender is guarded by
**Tamper Protection**, which blocks changes to it even from an administrator, by
design. To change Defender, turn Tamper Protection off in Windows Security first,
or install another antivirus so Windows moves Defender into passive mode.

## Watching in the background

Closing the window keeps the app in the notification area (quit from the tray
icon's menu). While it runs it rescans every two minutes and:

- tells you when a **new startup entry** appears, and
- switches an entry **back off** if you disabled it here and it re-enabled itself.

Only third-party entries you disabled are kept off; Windows' own entries are never
touched. Both behaviours, the interval and the notifications can be changed in
**Settings**, where you can also make the app start with Windows (in the tray).
Starting it "as administrator" lets the watcher also handle all-users entries and
services; setting that up needs administrator rights once.

## Activity and undo

The **Activity** tab lists alerts from this session and a history of every change
the app made (disable, enable, delete, delay, automatic re-disable, force stop,
service start/stop). Changes to startup entries have an **Undo** button.

## Running apps & memory

Lists running apps grouped by executable with publisher, process count, memory and
CPU, plus a chart of total memory use over the last five minutes. Click an app for
its own memory chart, its processes, and the services hosted inside each process
(this is how you see what each `svchost.exe` is doing). From there:

- **End** or **Suspend / Resume** a single process. A suspended process keeps its
  memory but uses no CPU.
- **Stop** a service.
- **Force stop** ends every process of the app.
- **Force stop & disable autostart** also stops the app's services and switches off
  every startup entry from its folder, so it stays gone after a reboot, like *Force
  stop* on Android. Everything it changed is in the history and can be undone.

Critical Windows processes (`csrss`, `winlogon`, `svchost`, ...) are protected and
cannot be ended.

**Memory alerts** (Settings): a notification when total memory use passes a
percentage, and optionally when a single app passes a size in MB.

## Administrator rights

Run the app normally to manage your own entries. Click **Relaunch as administrator**
in the top bar to change all-users entries, services, scheduled tasks and processes
owned by other users or the system.

## Installing

The app is a single `.exe` and runs from anywhere. To install it for your user
account (no administrator rights needed), either use **Settings > Install for this
user**, or run the packaged `AutostartManager-Setup.exe`. Installing copies the
program to `%LOCALAPPDATA%\Programs\Autostart Manager`, adds a Start Menu shortcut
and lists it under *Installed apps*, where it can be uninstalled the usual way.

Settings, history and delete backups live in `%APPDATA%\AutostartManager`.

## Building

Requirements: Rust (stable, the `x86_64-pc-windows-gnu` toolchain) and a MinGW-w64
install for `dlltool`, `as` and `windres`. If you don't have one:

```powershell
winget install BrechtSanders.WinLibs.POSIX.UCRT
```

Then:

```powershell
.\build.ps1 --release      # -> target\release\autostart-manager.exe
.\build.ps1 package        # release build, then dist\AutostartManager-Setup.exe and a portable copy
.\build.ps1 test           # unit tests
.\build.ps1 run --release  # build and launch
```

`build.ps1` puts the MinGW tools on PATH and calls `cargo`. Close the app (quit it
from the tray) before a release build, because Windows locks a running `.exe`.

Command-line switches: `--tray` starts hidden in the notification area,
`--install` / `--uninstall` run the installer steps (add `--quiet` for no prompts),
and `--list` prints what the scanner finds to the console (debug builds only, since
the release build has no console):

```powershell
.\build.ps1 run -- --list
```

## How it works

- `src/sources/registry.rs`, `approved.rs`: Run keys and the StartupApproved on/off records.
- `src/sources/startup_folder.rs`: Startup folders, resolving `.lnk` targets via `IShellLink`.
- `src/sources/store_apps.rs`: packaged-app startup tasks from `AppModel\SystemAppData`.
- `src/sources/scheduled_tasks.rs`: Task Scheduler COM API; also creates the delayed-start tasks.
- `src/sources/services.rs`: services and drivers from the registry, plus the Service Control Manager.
- `src/sources/extra.rs`, `wmi.rs`: policy keys, Active Setup, Winlogon and other hooks, WMI subscriptions.
- `src/fileinfo.rs`: publisher, Authenticode / catalog signature check and icon for a file.
- `src/watcher.rs`: the background scanner that reports new entries and re-disables blocked ones.
- `src/history.rs`, `src/store.rs`: the change history with undo, and settings stored as JSON.
- `src/processes.rs`: process snapshot (sysinfo), kill, suspend, and the force-stop logic.
- `src/tray.rs`, `src/instance.rs`, `src/notify.rs`: tray icon, single-instance guard, toasts.
- `src/installer.rs`: per-user install, uninstall and start-with-Windows.
- `src/app.rs` and `src/ui/`: application state and the egui user interface.
