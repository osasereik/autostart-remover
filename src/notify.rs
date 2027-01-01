//! Windows toast notifications. Failures are ignored: a toast is a courtesy, the
//! same message is always kept in the app's Activity tab.

pub fn toast(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        use tauri_winrt_notification::{Duration, Toast};
        // Toasts must be attributed to a registered app id. Without an installer
        // that registers our own, the PowerShell id is the standard stand-in.
        let shown = Toast::new(Toast::POWERSHELL_APP_ID)
            .title(&title)
            .text1(&body)
            .duration(Duration::Short)
            .show();
        if std::env::var_os("AUTOSTART_DEBUG").is_some() {
            eprintln!("toast {title:?}: {shown:?}");
        }
    });
}
