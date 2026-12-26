use serde_json::Value;

#[cfg(target_os = "android")]
use host::android;
#[cfg(windows)]
use host::desktop;
mod host;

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
            _ => return Err("未知设置".into()),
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
                return Err("无法打开系统设置".into());
            }
        }
        desktop::inbox_preferences(app.clone(), action).await?
    };
    info["version"] = Value::String(app.package_info().version.to_string());
    Ok(info)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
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
        .invoke_handler(tauri::generate_handler![mercury, preferences, diagnostics])
        .run(tauri::generate_context!())
        .expect("Mercury 启动失败");
}
