//! The main window owns the worker. Hiding it preserves transfers, destroying
//! it runs the normal shutdown path. No WebView timer is required to wake it.
use super::Host;
use tauri::{
    AppHandle, Manager, UserAttentionType,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

pub(crate) fn restore(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if window.show().is_err() {
        return;
    }
    let _ = window.unminimize();
    if let Some(host) = app.try_state::<Host>() {
        host.shared.lock().unwrap().set_tray(false);
    }
    let _ = window.request_user_attention(None);
    let _ = window.set_focus();
}

// Called from the transfer worker. Do not block it on a window operation or
// activate the window while the user is typing into another application.
pub(in crate::host) fn pending(app: &AppHandle, id: String) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(host) = handle.try_state::<Host>() else {
            return;
        };
        {
            let model = host.shared.lock().unwrap();
            if model.stopping
                || !model.in_tray
                || !model.prompt.as_ref().is_some_and(|p| p["id"] == id)
            {
                return;
            }
        }
        let Some(window) = handle.get_webview_window("main") else {
            return;
        };
        if window.show().is_ok() {
            let _ = window.unminimize();
            host.shared.lock().unwrap().set_tray(false);
            let _ = window.request_user_attention(Some(UserAttentionType::Informational));
        }
    });
}

pub(super) fn install(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "mercury-open", "打开 Mercury", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "mercury-quit", "退出 Mercury", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let icon = app
        .default_window_icon()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "Mercury icon missing"))?;
    TrayIconBuilder::with_id("mercury")
        .icon(icon.clone())
        .tooltip("Mercury")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|icon, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                restore(icon.app_handle());
            }
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            "mercury-open" => restore(app),
            "mercury-quit" => {
                if let Some(window) = app.get_webview_window("main") {
                    // Unlike close(), destroy() bypasses CloseRequested.
                    let _ = window.destroy();
                }
            }
            _ => {}
        })
        .build(app)?;
    Ok(())
}
