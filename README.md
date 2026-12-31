# Autostart Manager

A Windows desktop app, written in Rust, that shows **everything** that starts with
your PC and lets you switch it off, not just the handful of entries Task Manager lists.

## What it shows

| Source | Where it comes from | Task Manager shows it? |
|---|---|---|
| Run / RunOnce keys | `HKCU` and `HKLM` `...\CurrentVersion\Run`, including 32-bit `Wow6432Node` | partly |
| Startup folders | per-user and all-users Start Menu `Startup` folders | yes |
| Store apps | startup tasks of packaged apps (Spotify, WhatsApp, Slack, ...) | yes |
| Scheduled tasks | every task with an *At logon* or *At startup* trigger | **no** |
| Services | services set to start automatically (and the manual/disabled ones) | **no** |

Enabling and disabling Run-key and startup-folder entries writes the same
`StartupApproved` registry values Task Manager uses, so the two always agree.
Disabling a service sets it to *Manual* (not *Disabled*) so the app can still start
it on demand when you open the app yourself.

Microsoft and Windows components are hidden by default. Tick **Show Windows /
Microsoft items** to see them, but be careful: turning off Windows services or
tasks can break features.

Click any column header to sort by it; click again to reverse. This works in both
tables.

Microsoft Defender's services are shown but locked, with the checkbox disabled.
Defender is guarded by **Tamper Protection**, which blocks changes to it even from
an administrator, by design. To change Defender, turn Tamper Protection off in
Windows Security (Virus & threat protection > Manage settings) first, or install
another antivirus so Windows moves Defender into passive mode.

## Running apps & memory

The second tab lists running apps grouped by executable with process count, memory
and CPU, plus a bar for total system memory. Click an app to see its processes and
the startup entries that belong to it, then:

- **Force stop** ends every process of the app (and child processes) immediately.
- **Force stop & disable autostart** does that, stops the app's services and sets them
  to Manual, and switches off every startup entry from the app's folder, so it stays
  gone after a reboot. Like *Force stop* on Android. Everything it changed can be turned
  back on from the Startup tab.

Critical Windows processes (`csrss`, `winlogon`, `svchost`, ...) are protected and cannot
be ended.

## Administrator rights

Run the app normally to manage your own entries. Click **Relaunch as administrator**
in the top bar to change all-users entries, services, scheduled tasks and processes
owned by other users or the system.

## Building

Requirements: Rust (stable, the `x86_64-pc-windows-gnu` toolchain) and a MinGW-w64
install for `dlltool` / `as`. If you don't have one:

```powershell
winget install BrechtSanders.WinLibs.POSIX.UCRT
```

Then:

```powershell
.\build.ps1 --release      # -> target\release\autostart-manager.exe
.\build.ps1 test           # unit tests
.\build.ps1 run --release  # build and launch
```

`build.ps1` just puts the MinGW tools on PATH and calls `cargo`. With the MSVC
toolchain installed you can use plain `cargo build --release` instead.

For a quick text dump of what the scanner finds (useful for debugging):

```powershell
.\target\release\autostart-manager.exe --list
```

## How it works

- `src/sources/registry.rs`, `approved.rs`: Run keys and the StartupApproved on/off records.
- `src/sources/startup_folder.rs`: Startup folders, resolving `.lnk` targets via `IShellLink`.
- `src/sources/store_apps.rs`: packaged-app startup tasks from `AppModel\SystemAppData`.
- `src/sources/scheduled_tasks.rs`: Task Scheduler COM API, filtered to logon/boot triggers.
- `src/sources/services.rs`: services from the registry plus the Service Control Manager for status, start type and stop.
- `src/processes.rs`: process snapshot (sysinfo), process-tree kill, and the force-stop logic.
- `src/app.rs`: the egui user interface.
