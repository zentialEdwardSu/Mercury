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
        let in_tray = {
            let model = host.shared.lock().unwrap();
            if model.stopping || !model.pending_prompt().is_some_and(|p| p["id"] == id) {
                return;
            }
            model.in_tray
        };
        let Some(window) = handle.get_webview_window("main") else {
            return;
        };
        // WebView2 defers snapshots while minimized. Query the native
        // window even if its visibility event has not reached the model.
        if in_tray && window.show().is_ok() {
            host.shared.lock().unwrap().set_tray(false);
        }
        if in_tray || window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        if !window.is_focused().unwrap_or(false) {
            let _ = window.request_user_attention(Some(UserAttentionType::Informational));
        }
    });
}

struct Labels {
    open: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

fn open_text() -> String {
    format!(
        "{} {}",
        crate::language::text("Open", "打开"),
        env!("MERCURY_PRODUCT_NAME")
    )
}

fn quit_text() -> String {
    format!(
        "{} {}",
        crate::language::text("Quit", "退出"),
        env!("MERCURY_PRODUCT_NAME")
    )
}

pub(crate) fn refresh_labels(app: &AppHandle) {
    if let Some(labels) = app.try_state::<Labels>() {
        let _ = labels.open.set_text(open_text());
        let _ = labels.quit.set_text(quit_text());
    }
}

pub(super) fn install(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "mercury-open", open_text(), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "mercury-quit", quit_text(), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let icon = app
        .default_window_icon()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "Mercury icon missing"))?;
    TrayIconBuilder::with_id("mercury")
        .icon(icon.clone())
        .tooltip(env!("MERCURY_PRODUCT_NAME"))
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
    app.manage(Labels { open, quit });
    Ok(())
}
