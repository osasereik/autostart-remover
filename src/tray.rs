//! Notification-area icon and its menu.

use std::sync::mpsc::{channel, Receiver};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCmd {
    Open,
    ScanNow,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    pub rx: Receiver<TrayCmd>,
}

impl Tray {
    /// Must be called on the UI thread (the tray icon needs its message loop).
    /// `wake` is called after every command so a hidden UI loop picks it up.
    pub fn create(wake: impl Fn(TrayCmd) + Send + Sync + Clone + 'static) -> Option<Self> {
        let (tx, rx) = channel();

        let open = MenuItem::with_id("open", "Open Autostart Manager", true, None);
        let scan = MenuItem::with_id("scan", "Scan for changes now", true, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &scan, &PredefinedMenuItem::separator(), &quit]).ok()?;

        let icon = Icon::from_rgba(crate::icon::rgba(32), 32, 32).ok()?;
        let tray = TrayIconBuilder::new()
            .with_tooltip("Autostart Manager")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;

        let (tx_menu, wake_menu) = (tx.clone(), wake.clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let cmd = match e.id.0.as_str() {
                "open" => TrayCmd::Open,
                "scan" => TrayCmd::ScanNow,
                "quit" => TrayCmd::Quit,
                _ => return,
            };
            let _ = tx_menu.send(cmd);
            wake_menu(cmd);
        })));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            let open = matches!(
                e,
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                    | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
            );
            if open {
                let _ = tx.send(TrayCmd::Open);
                wake(TrayCmd::Open);
            }
        }));
        Some(Self { icon: tray, rx })
    }

    pub fn set_tooltip(&self, text: &str) {
        let _ = self.icon.set_tooltip(Some(text));
    }
}
