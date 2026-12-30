//! Shared update state. The UI can select an action and confirm a displayed
//! version. URLs, file names, checksums and the installer path stay native.
mod github;
#[cfg(windows)]
pub(crate) mod windows;

use super::{Model, Shared};
use serde_json::{Value, json};
use std::{fs, sync::Mutex};
use tauri::{AppHandle, Emitter, Manager};

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub(crate) struct Updates(Mutex<State>);

#[derive(Default)]
struct State {
    offer: Option<github::Offer>,
    ready: Option<Download>,
}

struct Download {
    path: tempfile::TempPath,
    hash: [u8; 32],
}

pub(super) fn idle(model: &Model) -> Result<()> {
    if model.working()
        || model.installing
        || model.exporting_log
        || model.stopping
        || model.active.is_some()
        || model.request.is_some()
        || model.prompt.is_some()
        || model.reconnect.is_some()
    {
        return Err("busy");
    }
    Ok(())
}

fn shared(app: &AppHandle) -> Result<Shared> {
    #[cfg(windows)]
    let host = app.state::<super::Host>();
    #[cfg(target_os = "android")]
    let host = super::android::host(app).map_err(|_| "storage")?;
    Ok(host.shared.clone())
}

fn download(app: &AppHandle, offer: &github::Offer) -> Result<Download> {
    let cache = app.path().app_cache_dir().map_err(|_| "storage")?;
    #[cfg(target_os = "android")]
    let cache = cache.join("updates");
    fs::create_dir_all(&cache).map_err(|_| "storage")?;
    let mut file = tempfile::Builder::new()
        .prefix("mercury-update-")
        .suffix(if cfg!(windows) { ".zip" } else { ".apk" })
        .tempfile_in(&cache)
        .map_err(|_| "storage")?;
    let mut previous = 0;
    let hash = offer.download(file.as_file_mut(), |received| {
        let percent = received * 100 / offer.size;
        if percent > previous {
            previous = percent;
            let _ = app.emit_to(
                tauri::EventTarget::webview("main"),
                "mercury-update-progress",
                percent,
            );
        }
    })?;
    file.as_file().sync_all().map_err(|_| "storage")?;
    Ok(Download {
        path: file.into_temp_path(),
        hash,
    })
}

fn install(app: &AppHandle, ui: &Shared, offer: &github::Offer, file: &Download) -> Result<()> {
    idle(&ui.lock().unwrap())?;
    let input = fs::File::open(&file.path).map_err(|_| "integrity")?;
    // Recheck after the user has had time to review the release notes. On
    // Windows, unpack the very same bytes that passed the digest check.
    #[cfg(windows)]
    let mut payload = Vec::new();
    #[cfg(target_os = "android")]
    let mut payload = std::io::sink();
    github::copy_verified(input, &mut payload, offer.size, &file.hash, |_| {})?;
    #[cfg(windows)]
    {
        windows::install(app, ui, payload)
    }
    #[cfg(target_os = "android")]
    {
        idle(&ui.lock().unwrap())?;
        let name = file
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("storage")?;
        let answer =
            super::android::install_update(app, name, &offer.version).map_err(|_| "installer")?;
        match answer["result"].as_str() {
            Some("opened") => Ok(()),
            Some("busy") => Err("busy"),
            Some("permission") => Err("permission"),
            Some("signature") => Err("signature"),
            _ => Err("installer"),
        }
    }
}

fn execute(app: &AppHandle, action: &str, version: Option<&str>) -> Result<Value> {
    if cfg!(mercury_dev) {
        return if action == "status" {
            Ok(json!({"development":true, "automatic":false, "offer":null, "ready":false}))
        } else {
            Err("development")
        };
    }
    let ui = shared(app)?;
    let db = ui.lock().unwrap().db.clone();
    let key = "auto_update_check";
    if matches!(action, "enable" | "disable") {
        db.set(key, action == "enable").map_err(|_| "storage")?;
        return Ok(json!({"automatic":action == "enable"}));
    }
    let automatic = db.get::<bool>(key).map_err(|_| "storage")?.unwrap_or(true);
    let updates = app.state::<Updates>();
    let mut state = updates.0.try_lock().map_err(|_| "pending")?;
    match action {
        "status" => {}
        "check" | "auto" => {
            if action == "check" || (automatic && state.ready.is_none()) {
                let next = github::check()?;
                if next.as_ref().map(|o| (&o.version, o.size))
                    != state.offer.as_ref().map(|o| (&o.version, o.size))
                {
                    state.ready = None;
                }
                state.offer = next;
            }
        }
        "download" | "install" => {
            let offer = state
                .offer
                .as_ref()
                .filter(|o| Some(o.version.as_str()) == version)
                .ok_or("stale")?;
            if action == "download" {
                state.ready = Some(download(app, offer)?);
            } else {
                let result = install(app, &ui, offer, state.ready.as_ref().ok_or("stale")?);
                if matches!(result, Err("integrity" | "signature")) {
                    state.ready = None;
                }
                result?;
            }
        }
        _ => return Err("invalid"),
    }
    Ok(json!({
        "automatic":automatic,
        "offer": state.offer.as_ref().map(|o| json!({"version":o.version,"size":o.size,"notes":o.notes})),
        "ready":state.ready.is_some()
    }))
}

pub(crate) async fn command(
    app: AppHandle,
    action: String,
    version: Option<String>,
) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || execute(&app, &action, version.as_deref()))
        .await
        .map_err(|_| "failed")?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defers_while_a_transfer_or_prompt_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = Model::load_named(dir.path(), "device".into()).unwrap();
        idle(&model).unwrap();
        model.installing = true;
        assert_eq!(idle(&model), Err("busy"));
        model.installing = false;
        model.request = Some(("peer".into(), true));
        assert_eq!(idle(&model), Err("busy"));
        model.request = None;
        model.prompt = Some(json!({"kind":"pair"}));
        assert_eq!(idle(&model), Err("busy"));
        model.prompt = None;
        model.busy = true;
        assert_eq!(idle(&model), Err("busy"));
    }
}
