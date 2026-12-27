//! Android host. All webview actions terminate here or in the shared Rust model.
mod direct;
mod media;
mod transport;
mod wifi;
use super::*;
pub(super) use direct::direct_lost;
use jni::{JNIEnv, objects::JObject, sys::jboolean};
use std::sync::OnceLock;
use tauri::{
    AppHandle, Manager, Wry,
    plugin::{Builder, PluginHandle, TauriPlugin},
};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_plugin_fs::{FsExt, OpenOptions};
use tauri_plugin_sharehub::{ShareFileOptions, SharehubExt};
pub(super) use transport::Transport;

struct Mobile(PluginHandle<Wry>);

pub(super) fn install_update(app: &AppHandle, file_name: &str, version: &str) -> Result<Value> {
    call(
        app,
        "installUpdate",
        json!({"fileName":file_name, "version":version}),
    )
}
pub fn init() -> TauriPlugin<Wry> {
    Builder::new("mercury-mobile")
        .setup(|app, api| {
            let handle =
                api.register_android_plugin(env!("MERCURY_APPLICATION_ID"), "MercuryPlugin")?;
            app.manage(Mobile(handle));
            Ok(())
        })
        .build()
}

// Only fixed, native operations cross the plugin boundary. Never pass a
// webview action, URI or filesystem path directly to execute.
fn call(app: &AppHandle, action: &str, data: Value) -> Result<Value> {
    app.state::<Mobile>()
        .0
        .run_mobile_plugin("execute", json!({"action":action,"data":data}))
        .map_err(err)
}

pub(crate) async fn language(app: &AppHandle, preference: Option<String>) -> Result<Value> {
    app.state::<Mobile>()
        .0
        .run_mobile_plugin_async(
            "execute",
            json!({"action":"language", "data":{"preference":preference}}),
        )
        .await
        .map_err(err)
}

pub async fn preferences(app: &AppHandle, action: &str) -> Result<Value> {
    if !matches!(action, "status" | "grant" | "settings") {
        return Err("unknown_setting".into());
    }
    let mut result: Value = app
        .state::<Mobile>()
        .0
        .run_mobile_plugin_async(
            "execute",
            json!({"action":"preferences","data":{"operation":action}}),
        )
        .await
        .map_err(err)?;
    let mut groups = Vec::new();
    if let Some(missing) = result["missing"].as_array() {
        for permission in missing {
            let group = match permission.as_str() {
                Some("android.permission.POST_NOTIFICATIONS") => "notifications",
                Some(
                    "android.permission.ACCESS_FINE_LOCATION"
                    | "android.permission.ACCESS_COARSE_LOCATION",
                ) => "location",
                Some("android.permission.ACCESS_LOCAL_NETWORK") => "local_network",
                _ => "nearby",
            };
            if !groups.contains(&group) {
                groups.push(group)
            }
        }
    }
    result["missing"] = json!(groups);
    Ok(result)
}

pub(super) struct Storage {
    app: AppHandle,
    imports: Mutex<()>,
    root: PathBuf,
}

// Android's foreground service can outlive a WebView. Keep the SDK and the
// worker process-scoped and initialize them off the main thread once plugins load.
static HOST: OnceLock<Host> = OnceLock::new();
pub(super) fn host(app: &AppHandle) -> Result<&'static Host> {
    static START: Mutex<()> = Mutex::new(());
    if let Some(host) = HOST.get() {
        return Ok(host);
    }
    let _start = START.lock().unwrap();
    if let Some(host) = HOST.get() {
        return Ok(host);
    }
    // ShareHub hands files to the app under Context.filesDir.
    let files = app.path().data_dir().map_err(err)?.join("files");
    fs::create_dir_all(&files).map_err(err)?;
    let root = files.canonicalize().map_err(err)?;
    let name = call(app, "deviceName", json!({}))?;
    let mut model = outbox::load(&root, name["name"].as_str().unwrap_or("Android"))?;
    let staging = root.join("mercury-staging");
    media::recover(app, &staging, &model.db)?;
    model
        .db
        .reconcile_deletions("deleted", |uri| {
            call(app, "mediaExists", json!({"uri":uri})).ok()?["exists"].as_bool()
        })
        .map_err(err)?;
    model.history = persistence::history(&model.db).map_err(err)?;
    model.foreground = transport::visible();
    let shared = Arc::new(Mutex::new(model));
    let sdk = transport::open(app, shared.clone())?;
    let host = Host {
        shared,
        runtime: sdk.runtime().clone(),
        state: Storage {
            app: app.clone(),
            imports: Mutex::new(()),
            root,
        },
    };
    let transport = Transport {
        sdk,
        app: app.clone(),
        staging,
    };
    host.notify_frontend(app.clone());
    host.spawn(move |ui, peer| worker::run(ui, peer, transport))
        .map_err(err)?;
    let host = HOST.get_or_init(|| host);
    // Callbacks before HOST was published only updated their atomics.
    let mut model = host.shared.lock().unwrap();
    model.set_foreground(transport::visible());
    model.wake();
    Ok(host)
}

impl Host {
    fn read_shares(&self) -> Result<()> {
        let _guard = self.state.imports.lock().unwrap();
        let dir = self.state.root.join("sharehub");
        if !dir.join("manifest.json").is_file() && !dir.join("mercury-import.json").is_file() {
            return Ok(());
        }
        call(&self.state.app, "claimShares", json!({}))?;
        let result = outbox::consume_shares(&self.state.root);
        let mut model = self.shared.lock().unwrap();
        let files = outbox::pending(&model.db, &self.state.root)?;
        if model.draft.files != files {
            model.journal.queue(files.len());
            model.draft(|d| d.files = files)?;
            if !model.busy {
                model.completion = None;
            }
            model.notify_view();
        }
        result
    }
    fn refresh_shares(&self) {
        if let Err(error) = self.read_shares() {
            let mut m = self.shared.lock().unwrap();
            m.journal.note(Code::ImportFailed);
            m.error = Some(error);
            m.notify_view();
        }
    }
    fn pick(&self, app: &AppHandle) -> Result<()> {
        let paths = app
            .dialog()
            .file()
            .blocking_pick_files()
            .unwrap_or_default();
        let _guard = self.state.imports.lock().unwrap();
        for path in paths {
            let FilePath::Url(uri) = path else {
                return Err("invalid_source".into());
            };
            if uri.scheme() != "content" {
                return Err("invalid_source".into());
            }
            let name = app
                .path()
                .file_name(uri.as_str())
                .unwrap_or_else(|| "File".into());
            let mut options = OpenOptions::new();
            options.read(true);
            let source = app
                .fs()
                .open(uri, options)
                .map_err(|_| "unreadable_selection")?;
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(err)?;
            let item = outbox::import(&self.state.root, &hex::encode(bytes), &name, source)?;
            let mut model = self.shared.lock().unwrap();
            model.draft(|d| d.files.push(item))?;
            let count = model.draft.files.len();
            model.journal.queue(count);
            if !model.busy {
                model.completion = None;
            }
            model.notify_view();
        }
        Ok(())
    }
    fn received(&self, id: &str) -> Result<(String, String, u64)> {
        let model = self.shared.lock().unwrap();
        let row = model
            .history
            .iter()
            .find(|r| r["id"] == id && r["incoming"] == true && r["status"] == "received")
            .ok_or("receipt_missing")?;
        Ok((
            row["uri"].as_str().ok_or("received_missing")?.into(),
            row["name"].as_str().ok_or("invalid_inbox_name")?.into(),
            row["size"].as_u64().ok_or("size_invalid")?,
        ))
    }
}

enum Outcome {
    Snapshot(Value),
    Share(&'static Host, media::ShareFile),
}

pub async fn mercury(app: AppHandle, action: String, data: Value) -> Result<Value> {
    let handle = app.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || -> Result<_> {
        let app = &handle;
        let host = host(app)?;
        let id = data["id"].as_str().unwrap_or_default();
        match action.as_str() {
            "pick" => {
                if let Err(error) = host.pick(app) {
                    let mut m = host.shared.lock().unwrap();
                    m.journal.note(Code::ImportFailed);
                    m.notify_view();
                    return Err(error);
                }
            }
            "share" => {
                let (uri, name, size) = host.received(id)?;
                return Ok(Outcome::Share(
                    host,
                    media::prepare_share(app, &uri, &name, size)?,
                ));
            }
            "deleteReceived" => {
                let (uri, name, size) = host.received(id)?;
                persistence::prepare_delete(&host.shared.lock().unwrap().db, id).map_err(err)?;
                media::delete_received(app, &uri, &name, size)?;
                let mut m = host.shared.lock().unwrap();
                if let Err(error) = m.mark_deleted(id) {
                    m.notify_view();
                    return Err(error);
                }
            }
            "foreground" => {
                // Android activity callbacks remain authoritative while JS is suspended.
                host.refresh_shares();
            }
            "snapshot" => {}
            _ => return host.action(&action, data).map(Outcome::Snapshot),
        }
        Ok(Outcome::Snapshot(host.shared.lock().unwrap().snapshot()))
    })
    .await
    .map_err(err)??;
    let (host, info) = match outcome {
        Outcome::Snapshot(value) => return Ok(value),
        Outcome::Share(host, info) => (host, info),
    };
    let window = app.get_webview_window("main").ok_or("window_unavailable")?;
    let opts = ShareFileOptions {
        mime_type: Some(info.mime_type.clone()),
        title: Some(info.name.clone()),
        ..Default::default()
    };
    match app.share().share_file(window, info.url.clone(), opts).await {
        Ok(()) => (),
        Err(e) if e.to_string().contains("Share cancelled") => (),
        Err(e) => return Err(format!("share_failed:{e}")),
    }
    Ok(host.shared.lock().unwrap().snapshot())
}

#[unsafe(export_name = concat!(env!("MERCURY_JNI_PREFIX"), "MainActivity_installerActive"))]
extern "system" fn installer_active(_: JNIEnv, _: JObject, active: jboolean) -> jboolean {
    let Some(host) = HOST.get() else {
        return 0;
    };
    if active != 0 {
        // Never block the UI on an in-flight operation or start while it is busy.
        return (!cfg!(mercury_dev)
            && host
                .shared
                .try_lock()
                .is_ok_and(|mut model| model.set_installer_active(true)))
        .into();
    }
    if let Ok(mut model) = host.shared.lock() {
        model.set_installer_active(false);
    }
    1
}

#[unsafe(export_name = concat!(env!("MERCURY_JNI_PREFIX"), "MainActivity_shareReady"))]
extern "system" fn share_ready(_: JNIEnv, _: JObject) {
    if let Some(host) = HOST.get() {
        tauri::async_runtime::spawn_blocking(move || host.refresh_shares());
    }
}

#[unsafe(export_name = concat!(env!("MERCURY_JNI_PREFIX"), "MercuryService_working"))]
extern "system" fn service_working(_: JNIEnv, _: JObject) -> jboolean {
    HOST.get()
        .is_some_and(|h| h.shared.try_lock().map_or(true, |m| m.active.is_some()))
        .into()
}
