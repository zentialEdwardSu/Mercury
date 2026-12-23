use serde_json::{Value, json};
use tauri::{
    AppHandle, Manager, Runtime,
    plugin::{Builder, PluginHandle, TauriPlugin},
};
use tauri_plugin_sharehub::{ShareFileOptions, SharehubExt};

struct MercuryMobile<R: Runtime>(PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("mercury-mobile")
        .setup(|app, api| {
            let handle =
                api.register_android_plugin("io.peerconnection.transferdemo", "MercuryPlugin")?;
            app.manage(MercuryMobile(handle));
            Ok(())
        })
        .build()
}

pub async fn preferences(app: &AppHandle, action: &str) -> Result<Value, String> {
    let state = app.state::<MercuryMobile<tauri::Wry>>();
    state
        .0
        .run_mobile_plugin_async(
            "execute",
            json!({"action":"preferences","data":{"operation":action}}),
        )
        .await
        .map_err(|error| error.to_string())
}

pub async fn mercury(app: AppHandle, action: String, data: Value) -> Result<Value, String> {
    let state = app.state::<MercuryMobile<tauri::Wry>>();
    let handle = &state.0;
    if action == "share" {
        let info: Value = handle
            .run_mobile_plugin_async("execute", json!({"action":"prepareShare","data":data}))
            .await
            .map_err(|error| format!("无法读取收件文件：{error}"))?;
        let url = info["url"].as_str().ok_or("收件文件不可用")?.to_owned();
        let window = app.get_webview_window("main").ok_or("窗口当前不可用")?;
        let options = ShareFileOptions {
            mime_type: info["mimeType"].as_str().map(str::to_owned),
            title: info["name"].as_str().map(str::to_owned),
            ..Default::default()
        };
        match app.share().share_file(window, url, options).await {
            Ok(()) => (),
            Err(error) if error.to_string().contains("Share cancelled") => (),
            Err(error) => return Err(format!("分享失败：{error}")),
        }
        return handle
            .run_mobile_plugin_async("execute", json!({"action":"snapshot","data":{}}))
            .await
            .map_err(|error| error.to_string());
    }
    handle
        .run_mobile_plugin_async("execute", json!({"action":action,"data":data}))
        .await
        .map_err(|error| error.to_string())
}
