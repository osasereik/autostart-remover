#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod elevation;
mod fileinfo;
mod history;
mod model;
mod processes;
mod sources;
mod store;

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--list") {
        list_to_console();
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([800.0, 500.0])
            .with_title("Autostart Manager"),
        ..Default::default()
    };
    eframe::run_native(
        "Autostart Manager",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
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
    println!("\n{} startup items ({} Windows/Microsoft).", scan.items.len(), scan.items.iter().filter(|i| i.is_windows).count());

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
