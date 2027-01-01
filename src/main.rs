#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod elevation;
mod fileinfo;
mod history;
mod icon;
mod installer;
mod instance;
mod model;
mod notify;
mod processes;
mod sources;
mod store;
mod tray;
mod ui;
mod watcher;

use std::sync::Arc;
use windows::core::HSTRING;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MESSAGEBOX_STYLE,
};

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let quiet = has("--quiet");

    if has("--list") {
        list_to_console();
        return Ok(());
    }
    if has("--uninstall") {
        uninstall_flow(quiet);
        return Ok(());
    }
    // A copy named like "AutostartManager-Setup.exe" behaves as the installer.
    let named_setup = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase()))
        .map_or(false, |stem| stem.contains("setup"));
    if has("--install") || named_setup {
        install_flow(quiet);
        return Ok(());
    }

    // An elevated relaunch passes --wait so it can outlive the copy that started it.
    let guard = instance::acquire(if has("--wait") { 8000 } else { 0 });
    if guard.is_none() {
        if !instance::signal_existing() {
            message(
                "Autostart Manager is already running, probably as administrator. Open it from its icon in the notification area.",
                MB_OK | MB_ICONINFORMATION,
            );
        }
        return Ok(());
    }

    let start_hidden = has("--tray");
    let icon = eframe::egui::IconData { rgba: icon::rgba(64), width: 64, height: 64 };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1240.0, 780.0])
            .with_min_inner_size([860.0, 520.0])
            .with_title(instance::WINDOW_TITLE)
            .with_icon(Arc::new(icon))
            .with_visible(!start_hidden),
        ..Default::default()
    };
    eframe::run_native(
        instance::WINDOW_TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, start_hidden, guard)))),
    )
}

fn message(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    let (text, title) = (HSTRING::from(text), HSTRING::from(installer::APP_NAME));
    unsafe { MessageBoxW(None, &text, &title, style) == IDYES }
}

/// Ask a running copy to exit and wait until it has let go of its files.
fn stop_running_copy() {
    if instance::signal_quit() {
        drop(instance::acquire(5000));
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

fn install_flow(quiet: bool) {
    if !quiet
        && !message(
            "Install Autostart Manager for your user account?\n\nIt is copied to your profile, gets a Start Menu shortcut and appears under Installed apps. No administrator rights are needed.",
            MB_YESNO | MB_ICONQUESTION,
        )
    {
        return;
    }
    stop_running_copy();
    match installer::install() {
        Ok(exe) => {
            if !quiet {
                let _ = std::process::Command::new(exe).spawn();
            }
        }
        Err(e) => {
            if quiet {
                eprintln!("{e}");
                std::process::exit(1);
            }
            message(&e, MB_OK | MB_ICONERROR);
        }
    }
}

fn uninstall_flow(quiet: bool) {
    if !quiet
        && !message(
            "Remove Autostart Manager from this computer?\n\nYour settings and history stay in your AppData folder.",
            MB_YESNO | MB_ICONQUESTION,
        )
    {
        return;
    }
    stop_running_copy();
    match installer::uninstall() {
        Ok(()) => {
            if !quiet {
                message("Autostart Manager was removed.", MB_OK | MB_ICONINFORMATION);
            }
        }
        Err(e) => {
            if quiet {
                eprintln!("{e}");
                std::process::exit(1);
            }
            message(&e, MB_OK | MB_ICONERROR);
        }
    }
}

/// Debug helper: `autostart-manager --list` prints every startup item and the
/// top memory consumers to the console instead of opening the window.
fn list_to_console() {
    let scan = sources::scan_all();
    for w in &scan.warnings {
        eprintln!("warning: {w}");
    }
    println!("{:<4} {:<9} {:<13} {:<40} {}", "on", "source", "scope", "name", "command");
    for it in &scan.items {
        println!(
            "{:<4} {:<9} {:<13} {:<40} {}",
            if it.enabled { "yes" } else { "no" },
            it.source.short(),
            it.scope.label(),
            truncate(&it.name, 40),
            truncate(&it.command, 90)
        );
    }
    println!(
        "\n{} startup items ({} Windows/Microsoft, {} flagged as unusual).",
        scan.items.len(),
        scan.items.iter().filter(|i| i.is_windows).count(),
        scan.items.iter().filter(|i| i.suspicious).count()
    );

    let mut mon = processes::Monitor::new();
    let t = std::time::Instant::now();
    let _ = mon.snapshot();
    let first = t.elapsed();
    let t = std::time::Instant::now();
    let snap = mon.snapshot();
    eprintln!("process snapshot: first {first:?}, second {:?}", t.elapsed());
    println!(
        "\nMemory: {} / {} used, {} available, {} processes in {} apps",
        processes::fmt_bytes(snap.used_memory),
        processes::fmt_bytes(snap.total_memory),
        processes::fmt_bytes(snap.available_memory),
        snap.process_count,
        snap.groups.len()
    );
    for g in snap.groups.iter().take(15) {
        let related = processes::related_startup_items(g, &scan.items).len();
        println!("{:>10}  {:>3} proc  {:<30} startup entries: {}", processes::fmt_bytes(g.memory), g.pids.len(), truncate(&g.name, 30), related);
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}
