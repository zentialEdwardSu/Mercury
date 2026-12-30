use serde_json::Value;

#[cfg(target_os = "android")]
use host::android;
#[cfg(windows)]
use host::desktop;
mod host;
mod language;

fn app_context() -> tauri::Context<tauri::Wry> {
    let mut context = tauri::generate_context!();
    // A TAURI_CONFIG windows array replaces the platform window list.
    // Set only the Dev title after Tauri merges tauri.windows.conf.json.
    if cfg!(all(windows, mercury_dev)) {
        let main = context
            .config_mut()
            .app
            .windows
            .iter_mut()
            .find(|w| w.label == "main")
            .expect("missing main window");
        main.title = env!("MERCURY_PRODUCT_NAME").into();
    }
    context
}

#[cfg(all(test, windows))]
#[test]
fn context_matches_the_distribution_channel() {
    let context = app_context();
    let id = if cfg!(mercury_dev) {
        "io.peerconnection.mercury.dev"
    } else {
        "io.peerconnection.mercury"
    };
    assert_eq!(context.config().identifier, id);
    let main = context
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .unwrap();
    assert_eq!(main.title, env!("MERCURY_PRODUCT_NAME"));
    assert!(!main.decorations, "Mercury draws its own Windows title bar");
    assert_eq!(context.package_info().name, env!("MERCURY_PRODUCT_NAME"));
    assert_eq!(
        context.package_info().version.to_string(),
        env!("MERCURY_VERSION")
    );
}

#[tauri::command]
async fn language(app: tauri::AppHandle, preference: Option<String>) -> Result<Value, String> {
    language::resolve(app, preference).await
}

#[tauri::command]
async fn update(
    app: tauri::AppHandle,
    action: String,
    version: Option<String>,
) -> Result<Value, &'static str> {
    host::updater::command(app, action, version).await
}

#[tauri::command]
async fn diagnostics(app: tauri::AppHandle, action: String) -> Result<Value, String> {
    host::diagnostics::command(app, action).await
}

#[tauri::command]
async fn mercury(app: tauri::AppHandle, action: String, data: Value) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    return android::mercury(app, action, data).await;
    #[cfg(windows)]
    return desktop::mercury(app, action, data).await;
}

// Only allow known system panels. Never forward a URI or command from the webview.
#[tauri::command]
async fn preferences(app: tauri::AppHandle, action: String) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    let mut info = android::preferences(&app, &action).await?;
    #[cfg(windows)]
    let mut info = {
        let target = match action.as_str() {
            "status" | "enableOpen" | "disableOpen" | "pickInbox" | "resetInbox" => None,
            "radios" => Some("ms-settings:privacy-radios"),
            "firewall" => Some("windowsdefender://network"),
            _ => return Err("unknown_setting".into()),
        };
        if let Some(uri) = target {
            use windows_sys::Win32::UI::Shell::ShellExecuteW;
            let link: Vec<u16> = uri.encode_utf16().chain([0]).collect();
            let result = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    link.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    1,
                )
            };
            if result as isize <= 32 {
                return Err("system_settings_failed".into());
            }
        }
        desktop::inbox_preferences(app.clone(), action).await?
    };
    info["version"] = Value::String(app.package_info().version.to_string());
    Ok(info)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    if !cfg!(mercury_dev) && host::updater::windows::run_helper() {
        return;
    }
    let builder = tauri::Builder::default().manage(host::updater::Updates::default());
    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_sharehub::init())
        .plugin(android::init());
    #[cfg(windows)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            desktop::tray::restore(app)
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            desktop::init(app)?;
            Ok(())
        });
    builder
        .invoke_handler(tauri::generate_handler![
            language,
            mercury,
            preferences,
            diagnostics,
            update
        ])
        .run(app_context())
        .expect("Mercury failed to start");
}
