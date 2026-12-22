use tauri::{
    AppHandle, Manager,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};

use crate::runtime::AppState;

pub(crate) fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

pub(crate) fn install(app: &AppHandle) -> tauri::Result<()> {
    let show_hide = MenuItem::with_id(app, "show-hide", "Show / Hide", true, None::<&str>)?;
    let refresh = MenuItem::with_id(app, "refresh", "Refresh All", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_hide, &refresh, &quit])?;
    let mut tray = TrayIconBuilder::with_id("devpulse")
        .tooltip("Devpulse")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show-hide" => {
                if let Some(window) = app.get_webview_window("main") {
                    if window.is_visible().unwrap_or(false)
                        && !window.is_minimized().unwrap_or(false)
                    {
                        let _ = window.hide();
                    } else {
                        show_main_window(app);
                    }
                }
            }
            "refresh" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = app.state::<AppState>().refresh_all(&app).await {
                        tracing::warn!(%error, "Unable to refresh projects");
                    }
                });
            }
            "quit" => {
                let app=app.clone();
                tauri::async_runtime::spawn(async move {
                    use devpulse_core::SessionRepository;
                    use tauri_plugin_dialog::DialogExt;
                    let result=app.state::<AppState>().repository.recovery_sessions().await;
                    if result.is_ok_and(|sessions|crate::session_runtime::can_quit(sessions.into_iter().map(|s|s.state))) {
                        app.exit(0);
                    } else {
                        show_main_window(&app);
                        app.dialog().message("Stop active simulated sessions in Sessions before quitting. If session state is unavailable, reload it first.").title("Sessions are still active").show(|_|{});
                    }
                });
            },
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}
