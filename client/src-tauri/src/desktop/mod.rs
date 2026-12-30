//! Windows-specific storage, UI and network integration.
use super::*;
use peer_platform_windows::WindowsKeyProtection;
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;
mod network;
mod received;
pub(super) use network::{DirectAdapter, direct_lost, next_lan};
pub(super) mod state;
pub(super) mod transport;
pub(crate) mod tray;

impl Model {
    fn open_parent(path: &Path) -> Result<()> {
        let folder = path
            .parent()
            .filter(|p| p.is_absolute() && p.is_dir())
            .ok_or("folder_moved")?;
        std::process::Command::new("explorer.exe")
            .arg(folder)
            .spawn()
            .map_err(err)?;
        Ok(())
    }
    pub(super) fn stamp(path: &Path) -> Result<String> {
        use std::os::windows::fs::MetadataExt;
        let meta = path.symlink_metadata().map_err(|_| "file_moved")?;
        if !path.is_absolute()
            || meta.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                != 0
        {
            return Err("file_changed".into());
        }
        if meta.is_dir() {
            return Ok(format!("directory-{:?}", meta.created().map_err(err)?));
        }
        if !meta.is_file() {
            return Err("file_changed".into());
        }
        Ok(format!(
            "{:?}-{:?}-{}",
            meta.created().map_err(err)?,
            meta.modified().map_err(err)?,
            meta.len()
        ))
    }
    pub(super) fn saved(&mut self, path: &Path, peer: &str, open: bool) {
        let stamp = Self::stamp(path).ok();
        let directory = path.is_dir();
        self.append(json!({"id":id(),"time":millis(),"name":path.file_name().unwrap_or_default().to_string_lossy(),
          "size":path.metadata().map_or(0,|m|m.len()),"peer":peer,"incoming":true,"status":"received",
          "storedPath":path,"stamp":stamp,"deletable":!directory && stamp.is_some(),"folder":true,
          "directory":directory,"shareable":false}));
        if open
            && self.open_after
            && let Err(e) = Self::open_parent(path)
        {
            self.error = Some(e);
        }
    }
    pub(super) fn received_action(&mut self, target: &str, action: &str) -> Result<()> {
        let item = self
            .history
            .iter_mut()
            .find(|v| v["id"] == target && v["incoming"] == true)
            .ok_or("receipt_missing")?;
        let path = PathBuf::from(item["storedPath"].as_str().ok_or("location_missing")?);
        if item["status"] != "received"
            || item["stamp"] != Self::stamp(&path)?
            || item["size"].as_u64() != path.metadata().ok().map(|m| m.len())
        {
            return Err(if action == "deleteReceived" {
                "file_changed_kept"
            } else {
                "file_changed"
            }
            .into());
        }
        match action {
            "openFolder" => return Self::open_parent(&path),
            "openReceived" if item["directory"] == true => {
                std::process::Command::new("explorer.exe")
                    .arg(&path)
                    .spawn()
                    .map_err(err)?;
                return Ok(());
            }
            _ if item["directory"] == true => return Err("request_invalid".into()),
            "openReceived" => return received::open(&path),
            "copyReceived" => return received::copy(&path),
            "deleteReceived" if item["deletable"] == true => {}
            _ => return Err("request_invalid".into()),
        }
        persistence::prepare_delete(&self.db, target).map_err(err)?;
        if !Self::stamp(&path).is_ok_and(|stamp| item["stamp"] == stamp) {
            self.db
                .write(|tx| {
                    tx.execute(
                        "UPDATE transfers SET deleting=0 WHERE item_id=? AND incoming=1",
                        [target],
                    )
                    .map(drop)
                })
                .map_err(err)?;
            return Err("file_changed_kept".into());
        }
        fs::remove_file(&path).map_err(err)?;
        self.mark_deleted(target)
    }
}

pub(crate) fn language(app: &tauri::AppHandle, preference: Option<&str>) -> Result<Value> {
    let host = app.state::<Host>();
    let db = host.shared.lock().unwrap().db.clone();
    let choice = if let Some(pref) = preference {
        db.set("language", pref).map_err(err)?;
        pref.to_owned()
    } else {
        db.get::<String>("language")
            .map_err(err)?
            .unwrap_or_else(|| "system".into())
    };
    Ok(crate::language::windows_preference(&choice))
}

fn shutdown(ui: &Shared, thread: std::thread::JoinHandle<()>) {
    {
        let mut m = ui.lock().unwrap();
        m.stopping = true;
        m.attention = None;
        m.cancel = true;
        m.wake();
    }
    let _ = thread.join();
}
pub(super) type Storage = Arc<state::State>;
pub fn init(app: &mut tauri::App) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let state = Arc::new(state::State::open(None)?);
    let shared = Arc::new(Mutex::new(Model::load(state.root())?));
    let runtime = PeerRuntime::open_protected(state.runtime(), &WindowsKeyProtection)?;
    app.manage(Host {
        state: state.clone(),
        shared: shared.clone(),
        runtime,
    });
    let main = app
        .get_webview_window("main")
        .ok_or_else(|| io::Error::other("window_missing"))?;
    // Limit this to the embedded browser. The native tray menu and text editing
    // shortcuts are independent of the WebView2 page menu.
    main.with_webview(|view| {
        // SAFETY: Tauri runs this callback on the controller's owning UI thread.
        let result = unsafe {
            view.controller()
                .CoreWebView2()
                .and_then(|webview| webview.Settings())
                .and_then(|settings| settings.SetAreDefaultContextMenusEnabled(false))
        };
        if let Err(error) = result {
            eprintln!("Could not disable default WebView2 menus ({error})");
        }
    })?;
    // If the shell cannot create a tray icon, keep the normal close behavior.
    language(app.handle(), None)?;
    let tray_ready = tray::install(app).is_ok();
    // A minimized window still needs to be restored when tray setup fails.
    shared.lock().unwrap().attention = Some(app.handle().clone());
    app.state::<Host>().notify_frontend(app.handle().clone());
    let window = main.clone();
    let stop = shared.clone();
    let thread = app.state::<Host>().spawn(move |ui, runtime| {
        let service = mi::spawn(ui.clone(), state.clone());
        transport::run(ui, runtime, state);
        if let Ok(handle) = service {
            let _ = handle.join();
        }
    })?;
    let handle = Mutex::new(Some(thread));
    main.on_window_event(move |event| match event {
        tauri::WindowEvent::CloseRequested { api, .. } if tray_ready && window.hide().is_ok() => {
            api.prevent_close();
            stop.lock().unwrap().set_tray(true);
        }
        tauri::WindowEvent::Destroyed => {
            if let Some(t) = handle.lock().unwrap().take() {
                shutdown(&stop, t)
            }
        }
        tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. })
            if !paths.is_empty() =>
        {
            let ui = stop.clone();
            let paths = paths.clone();
            tauri::async_runtime::spawn_blocking(move || Model::drop_paths(&ui, paths));
        }
        _ => {}
    });
    Ok(())
}
// Paths come exclusively from the native folder chooser or Known Folders.
pub async fn inbox_preferences(app: tauri::AppHandle, action: String) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<Host>();
        let current = host.state.inbox_override();
        let mut selected = None;
        if action == "pickInbox" {
            if host.shared.lock().unwrap().working() {return Err("location_busy".into());}
            let mut picker = app.dialog().file().set_title(crate::language::text("Choose download folder", "选择接收文件夹"));
            if let Some(start) = current
                .as_ref()
                .ok()
                .and_then(|v| v.clone())
                .or_else(|| state::default_inbox().ok())
                && start.is_dir()
            {
                picker = picker.set_directory(start);
            }
            selected = picker
                .blocking_pick_folder()
                .map(|file| file.into_path().map_err(err))
                .transpose()?;
        }
        if selected.is_some() || action == "resetInbox" {
            let mut m = host.shared.lock().unwrap();
            if m.working() {
                return Err("location_busy".into());
            }
            if let Some(path) = selected {
                host.state
                    .set_inbox(&path)
                    .map_err(|_| "folder_unwritable")?;
            } else {
                state::default_inbox().map_err(|_| "downloads_unavailable")?;
                host.state
                    .reset_inbox()
                    .map_err(|_| "reset_failed")?;
            }
            // Config holds a snapshot of the inbox. Retire any idle session.
            m.mi.reload();
            m.notify_view();
            m.restart = true;
            m.wake();
        }
        let open_after = {
            let mut m = host.shared.lock().unwrap();
            if matches!(action.as_str(),"enableOpen"|"disableOpen") {
                let value=action=="enableOpen";
                m.db.set("open_after", value).map_err(err)?;
                m.open_after=value;
            }
            m.open_after
        };
        let saved = host.state.inbox_override();
        let custom = !matches!(saved, Ok(None));
        let path = match saved {
            Ok(Some(path)) => Some(path),
            Ok(None) => state::default_inbox().ok(),
            Err(_) => None,
        };
        Ok(json!({"inbox":path.map(|p|p.to_string_lossy().into_owned()),"customInbox":custom,"openAfter":open_after}))
    })
    .await
    .map_err(err)?
}

pub async fn mercury(app: tauri::AppHandle, action: String, data: Value) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<Host>();
        if matches!(action.as_str(), "pick" | "pickFolder") {
            let dialog = app.dialog().file();
            let files = if action == "pickFolder" {
                dialog.blocking_pick_folder().into_iter().collect()
            } else {
                dialog.blocking_pick_files().unwrap_or_default()
            };
            let paths = files
                .into_iter()
                .map(|p| p.into_path().map_err(err))
                .collect::<Result<Vec<_>>>()?;
            let mut m = host.shared.lock().unwrap();
            if !paths.is_empty() {
                m.add(paths)?
            }
            Ok(m.snapshot())
        } else {
            host.action(&action, data)
        }
    })
    .await
    .map_err(err)?
}

#[cfg(test)]
mod probe;
#[cfg(test)]
mod tests;
