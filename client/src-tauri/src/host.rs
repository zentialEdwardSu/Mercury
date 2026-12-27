//! Shared Tauri model. Only metadata and opaque IDs reach the WebView.
#[cfg(target_os = "android")]
#[path = "android/mod.rs"]
pub(crate) mod android;
#[cfg(windows)]
#[path = "desktop/mod.rs"]
pub(crate) mod desktop;
#[path = "diagnostics.rs"]
pub(crate) mod diagnostics;
#[cfg(any(target_os = "android", test))]
#[path = "outbox.rs"]
mod outbox;
#[path = "updater/mod.rs"]
pub(crate) mod updater;
#[path = "worker.rs"]
mod worker;
use diagnostics::{Code, Journal, Metrics};
use peer_runtime::PeerRuntime;
#[path = "persistence.rs"]
mod persistence;
use mercury_core::database::{DeviceSettings as Preference, DeviceStore, SqliteStore};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{Emitter, EventTarget};

#[cfg(target_os = "android")]
use android::Storage;
#[cfg(windows)]
use desktop::Storage;

type Shared = Arc<Mutex<Model>>;

/// One model and one authenticated peer runtime per application process.
struct Host {
    state: Storage,
    shared: Shared,
    runtime: PeerRuntime,
}
impl Host {
    fn notify_frontend(&self, app: tauri::AppHandle) {
        let mut logs = self.shared.lock().unwrap().journal.changed.subscribe();
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            while logs.changed().await.is_ok() {
                let _ = handle.emit_to(EventTarget::webview("main"), "mercury-log", ());
            }
        });
        let mut changes = self.shared.lock().unwrap().view_changed.subscribe();
        tauri::async_runtime::spawn(async move {
            while changes.changed().await.is_ok() {
                let revision = *changes.borrow_and_update();
                let _ = app.emit_to(EventTarget::webview("main"), "mercury-change", revision);
            }
        });
    }

    fn spawn(
        &self,
        run: impl FnOnce(Shared, PeerRuntime) + Send + 'static,
    ) -> io::Result<std::thread::JoinHandle<()>> {
        let ui = self.shared.clone();
        let runtime = self.runtime.clone();
        std::thread::Builder::new()
            .name("mercury-peer".into())
            .spawn(move || run(ui, runtime))
    }
    fn action(&self, action: &str, data: Value) -> Result<Value> {
        let mut model = self.shared.lock().unwrap();
        if let Err(error) = model.act(action, data, &self.runtime) {
            // An action may have changed the model before a persistence error.
            model.notify_view();
            return Err(error);
        }
        if !matches!(action, "snapshot" | "foreground") {
            // A delayed command reply must not be the only way the WebView
            // can learn that a prompt or completion has been consumed.
            model.notify_view();
        }
        Ok(model.snapshot())
    }
}

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!(
        "{:x}-{}",
        millis(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}
#[derive(Clone, PartialEq)]
struct Item {
    id: String,
    path: PathBuf,
    name: String,
    size: u64,
    modified: u64,
}
impl Item {
    fn new(path: PathBuf) -> Result<Self> {
        let meta = path.metadata().map_err(err)?;
        if !meta.is_file() || !path.is_absolute() {
            return Err("select_local".into());
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("filename_invalid")?
            .to_owned();
        Ok(Self {
            id: id(),
            path,
            name,
            size: meta.len(),
            modified: modified(&meta),
        })
    }
    fn missing(&self) -> bool {
        self.path.metadata().map_or(true, |m| {
            !m.is_file() || m.len() != self.size || modified(&m) != self.modified
        })
    }
}
fn modified(m: &fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |v| v.as_millis() as u64)
}
#[derive(Default, Clone)]
struct Draft {
    name: String,
    files: Vec<Item>,
}
fn valid(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 48 && !name.chars().any(mercury_core::book::invisible)
}
struct Model {
    journal: Journal,
    changed: tokio::sync::watch::Sender<()>,
    view_changed: tokio::sync::watch::Sender<u64>,
    #[cfg(all(test, windows))]
    probe_lan: Option<peer_runtime::ConnectedPeer>,
    view_revision: u64,
    wake_blocking: Arc<Condvar>,
    #[cfg(any(test, target_os = "android"))]
    root: PathBuf,
    db: SqliteStore,
    draft: Draft,
    preferences: BTreeMap<String, Preference>,
    forget: mercury_core::ForgetQueue,
    history: Vec<Value>,
    #[cfg(windows)]
    open_after: bool,
    stage: &'static str,
    last_seen: BTreeMap<String, std::time::Instant>,
    peers: Vec<Value>,
    stopping: bool,
    installing: bool,
    exporting_log: bool,
    foreground: bool,
    #[cfg(windows)]
    in_tray: bool,
    #[cfg(windows)]
    attention: Option<tauri::AppHandle>,
    restart: bool,
    request: Option<(String, bool)>,
    recovery: mercury_core::Recovery,
    reconnect: Option<worker::Reconnect>,
    cancel: bool,
    busy: bool,
    closing: bool,
    #[cfg(target_os = "android")]
    wifi_issue: Option<String>,
    operation_id: String,
    prompt_generation: u64,
    prompt: Option<Value>,
    response: Option<String>,
    active: Option<Value>,
    completion: Option<Value>,
    error: Option<String>,
}
impl Model {
    #[cfg(windows)]
    fn load(root: &Path) -> io::Result<Self> {
        Self::load_named(
            root,
            std::env::var("COMPUTERNAME")
                .ok()
                .filter(|s| valid(s))
                .unwrap_or_else(|| "Windows".into()),
        )
    }
    fn load_named(root: &Path, fallback: String) -> io::Result<Self> {
        let db = SqliteStore::open(root)?;
        #[cfg(windows)]
        db.reconcile_deletions("deleted", |location| {
            mercury_core::database::file_exists(Path::new(location))
        })?;
        let mut draft = persistence::draft(&db, fallback)?;
        let history = persistence::history(&db)?;
        let suppressed = persistence::cleanup(&db)?;
        draft.files.retain(|item| !suppressed.contains(&item.id));
        Ok(Self {
            journal: Journal::open(db.clone())?,
            db: db.clone(),
            changed: tokio::sync::watch::channel(()).0,
            view_changed: tokio::sync::watch::channel(0).0,
            view_revision: 0,
            wake_blocking: Arc::default(),
            #[cfg(any(test, target_os = "android"))]
            root: root.into(),
            draft,
            history,
            preferences: db.devices()?,
            forget: mercury_core::ForgetQueue::with_store(Arc::new(db.clone()))?,
            stopping: false,
            installing: false,
            exporting_log: false,
            foreground: true,
            #[cfg(windows)]
            in_tray: false,
            #[cfg(windows)]
            attention: None,
            #[cfg(windows)]
            open_after: db.get("open_after")?.unwrap_or(false),
            stage: "discovering",
            last_seen: BTreeMap::new(),
            peers: vec![],
            restart: false,
            request: None,
            recovery: mercury_core::Recovery::default(),
            reconnect: None,
            cancel: false,
            busy: false,
            closing: false,
            #[cfg(target_os = "android")]
            wifi_issue: None,
            operation_id: id(),
            prompt_generation: 0,
            prompt: None,
            response: None,
            active: None,
            completion: None,
            #[cfg(all(test, windows))]
            probe_lan: None,
            error: None,
        })
    }
    fn update_pref(&mut self, id: &str, edit: impl FnOnce(&mut Preference)) -> io::Result<()> {
        let current = self.preferences.get(id);
        let mut next = current.cloned().unwrap_or_default();
        edit(&mut next);
        if current != Some(&next) {
            self.db.put_device(id, &next)?;
            self.preferences.insert(id.into(), next);
        }
        Ok(())
    }
    fn draft(&mut self, change: impl FnOnce(&mut Draft)) -> Result<()> {
        let mut draft = self.draft.clone();
        change(&mut draft);
        persistence::save_draft(&self.db, &draft).map_err(err)?;
        self.draft = draft;
        Ok(())
    }
    fn history(&mut self, name: &str, size: u64, peer: &str, incoming: bool, status: &str) {
        let value = json!({"id":id(),"time":millis(),"name":name,"size":size,"peer":peer,"incoming":incoming,"status":status});
        self.append(value);
    }
    fn sent(&mut self, item: &Item, peer: &str) {
        let receipt = json!({"id":id(),"time":millis(),"name":item.name,"size":item.size,
            "peer":peer,"incoming":false,"status":"sent"});
        let saved = persistence::append(
            &self.db,
            &receipt,
            Some(persistence::Completion::Sent(&item.id)),
        );
        self.draft.files.retain(|file| file.id != item.id);
        if saved.is_err() {
            // Preserve evidence of a confirmed send if only the draft write failed.
            let fallback = persistence::append(
                &self.db,
                &receipt,
                Some(persistence::Completion::Suppress(&item.id)),
            );
            self.journal.note(Code::QueueFailed);
            self.error = Some(
                if fallback.is_err() {
                    "receipt_lost"
                } else {
                    "sent_queue_error"
                }
                .into(),
            );
        } else {
            #[cfg(target_os = "android")]
            if outbox::finish_cleanup(&self.db, &self.root, item).is_err() {
                self.journal.note(Code::QueueFailed);
                self.error = Some("sent_cleanup".into());
            }
        }
        self.remember(receipt);
    }
    fn published(&mut self, p: mercury_core::Publication, peer: &str) {
        self.append(json!({"id":id(),"time":millis(),"name":p.name,"size":p.size,
            "peer":peer,"incoming":true,"status":"received","uri":p.uri,"deletable":true,"shareable":true}));
    }
    fn mark_deleted(&mut self, target: &str) -> Result<()> {
        let item = self
            .history
            .iter_mut()
            .find(|r| r["id"] == target && r["incoming"] == true)
            .ok_or("receipt_missing")?;
        persistence::mark_deleted(&self.db, target).map_err(err)?;
        if let Some(record) = item.as_object_mut() {
            record.remove("stamp");
            record.remove("uri");
            record.remove("shareable");
        }
        item["deletable"] = false.into();
        item["status"] = "deleted".into();
        Ok(())
    }
    fn complete_transfer(&mut self, name: &str, peer: &str, incoming: bool, count: usize) {
        self.journal.record(
            if incoming {
                Code::ReceiveDone
            } else {
                Code::SendDone
            },
            Metrics {
                count: Some(count as u64),
                ..Default::default()
            },
        );
        let name = if count > 1 {
            format!("/batch/{count}")
        } else {
            name.into()
        };
        self.completion = Some(json!({"id":id(),"name":name,"peer":peer,"incoming":incoming}));
    }
    fn append(&mut self, value: Value) {
        if persistence::append(&self.db, &value, None).is_err() {
            self.journal.note(Code::History);
            self.error = Some("history_failed".into());
        }
        self.remember(value);
    }
    fn remember(&mut self, value: Value) {
        let code = match value["status"].as_str() {
            Some("sent") => Code::Sent,
            Some("received") => Code::Saved,
            Some("cancelled") => Code::Cancelled,
            Some("rejected") => Code::Rejected,
            Some("outcome_unknown") => Code::Unknown,
            Some("receipt_error") => Code::Teardown,
            _ => Code::Failed,
        };
        let mut metrics = self
            .active
            .as_ref()
            .map(Metrics::active)
            .unwrap_or_default();
        metrics.size = value["size"].as_u64();
        self.journal.record(code, metrics);
        self.history.insert(0, value);
    }
    fn snapshot(&mut self) -> Value {
        // Order replies by the point where the host reads the model. IPC
        // replies can reach the webview in a different order.
        self.view_revision += 1;
        let files: Vec<_> = self
            .draft
            .files
            .iter()
            .map(|f| json!({"id":f.id,"name":f.name,"size":f.size,"missing":f.missing()}))
            .collect();
        let history: Vec<_> = self
            .history
            .iter()
            .cloned()
            .map(|mut v| {
                if let Some(m) = v.as_object_mut() {
                    m.remove("storedPath");
                    m.remove("stamp");
                    m.remove("uri");
                }
                v
            })
            .collect();
        // Only one view of the exchange is valid at a time. A saved item in
        // the history is not a receipt for a batch that is still running.
        let transfer = if self.busy {
            json!({"kind":"running","id":self.operation_id,"stage":self.stage,
                "active":self.active.as_ref().filter(|_| !self.closing),"canCancel":self.can_cancel()})
        } else if let Some(receipt) = &self.completion {
            json!({"kind":"completed","completion":receipt})
        } else {
            json!({"kind":"idle"})
        };
        json!({"revision":self.view_revision,"transfer":transfer,"android":cfg!(target_os="android"),
            "name":self.draft.name,"files":files,"peers":self.peers,"history":history,
            "prompt":self.prompt,"error":self.error})
    }

    fn notify_view(&mut self) {
        self.view_revision += 1;
        self.view_changed.send_replace(self.view_revision);
    }

    fn set_stage(&mut self, stage: &'static str) {
        if self.stage != stage {
            self.stage = stage;
            self.notify_view();
        }
    }
    fn begin_operation(&mut self) {
        self.journal.begin();
        self.operation_id = id();
        self.busy = true;
        self.closing = false;
        self.completion = None;
        self.error = None;
    }
    fn can_cancel(&self) -> bool {
        self.busy && !self.cancel && !self.stopping && !self.closing
    }
    fn close_operation(&mut self) {
        // A request queued during receipt drain and a pending retry still
        // belong to live operations. Only retire the finished exchange.
        if self.busy && !self.closing && self.request.is_none() && self.reconnect.is_none() {
            self.closing = true;
            self.journal.note(Code::Closing);
            self.stage = "closing";
            self.prompt_generation += 1;
            self.prompt = None;
            self.response = None;
            self.wake();
            self.notify_view();
        }
    }
    // UI actions and native lifecycle callbacks update predicates under the
    // same mutex. Wake both the async worker and synchronous SDK callbacks.
    fn wake(&self) {
        self.changed.send_replace(());
        self.wake_blocking.notify_all();
    }
    // The system installer runs in a different activity. Its lifetime must
    // exclude automatic receives as well as sends initiated by our UI.
    #[cfg(any(test, target_os = "android"))]
    fn set_installer_active(&mut self, active: bool) -> bool {
        if active && (!self.foreground || updater::idle(self).is_err()) {
            return false;
        }
        if self.installing != active {
            self.installing = active;
            self.restart = true;
            self.wake();
        }
        true
    }
    fn set_foreground(&mut self, visible: bool) {
        // WebView visibility events may arrive after WM_CLOSE.
        #[cfg(windows)]
        let foreground = visible && !self.in_tray;
        #[cfg(target_os = "android")]
        let foreground = visible;
        if self.foreground != foreground {
            self.foreground = foreground;
            #[cfg(target_os = "android")]
            if !foreground && let Some(prompt) = self.prompt.take() {
                if prompt["kind"] == "code" {
                    self.cancel = true
                }
                self.response = Some("no".into());
            }
            self.restart = true;
            self.wake();
            self.notify_view();
        }
    }
    #[cfg(windows)]
    fn set_tray(&mut self, hidden: bool) {
        self.in_tray = hidden;
        self.set_foreground(!hidden);
    }
    fn ask(&mut self, mut p: Value) {
        self.prompt_generation += 1;
        p["id"] = id().into();
        self.response = None;
        #[cfg(windows)]
        if self.in_tray
            && let Some(app) = &self.attention
        {
            desktop::tray::pending(app, p["id"].as_str().unwrap().to_owned());
        }
        self.prompt = Some(p);
        self.wake();
        self.notify_view();
    }
    #[cfg(windows)]
    fn add(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let items = paths
            .into_iter()
            .map(Item::new)
            .collect::<Result<Vec<_>>>()
            .inspect_err(|_| self.journal.note(Code::ImportFailed))?;
        self.draft(|d| {
            for item in items {
                if let Some(old) = d.files.iter_mut().find(|old| old.path == item.path) {
                    *old = item
                } else {
                    d.files.push(item)
                }
            }
        })?;
        self.journal.queue(self.draft.files.len());
        if !self.busy {
            self.completion = None;
        }
        Ok(())
    }
    fn remove(&mut self, target: &str) -> Result<()> {
        #[cfg(target_os = "android")]
        {
            if let Some(file) = self.draft.files.iter().find(|f| f.id == target).cloned() {
                persistence::withdraw(&self.db, target).map_err(err)?;
                self.draft.files.retain(|f| f.id != target);
                if outbox::finish_cleanup(&self.db, &self.root, &file).is_err() {
                    self.error = Some("cleanup_pending".into());
                }
            }
            Ok(())
        }
        #[cfg(windows)]
        self.draft(|d| d.files.retain(|f| f.id != target))
    }
    fn act(&mut self, action: &str, data: Value, runtime: &PeerRuntime) -> Result<()> {
        let target = data["id"].as_str().unwrap_or("");
        let value = data["value"].as_bool().unwrap_or(false);
        match action {
            "snapshot" => {}
            "foreground" => self.set_foreground(value),
            #[cfg(windows)]
            "openFolder" | "deleteReceived" => {
                self.received_action(target, action == "deleteReceived")?
            }
            "dismiss" => self.error = None,
            "dismissCompletion" => {
                if !self.busy && self.completion.as_ref().is_some_and(|c| c["id"] == target) {
                    self.completion = None;
                }
            }
            "cancel" => {
                if !self.can_cancel() || target != self.operation_id {
                    return Ok(());
                }
                self.journal.note(Code::Cancel);
                self.cancel = true;
                self.prompt = None;
                self.response = Some("no".into());
                self.request = None;
                self.wake();
            }
            "respond" => {
                if self.prompt.as_ref().is_none_or(|p| p["id"] != target) {
                    return Err("request_invalid".into());
                }
                self.response = Some(data["value"].as_str().unwrap_or("no").into());
                if self.prompt.as_ref().is_some_and(|p| p["kind"] == "receive")
                    && data["value"] == "yes"
                {
                    self.journal.note(Code::Accepted);
                }
                if self.prompt.as_ref().is_some_and(|p| p["kind"] == "code") {
                    self.cancel = true;
                }
                self.prompt = None;
                self.wake();
            }
            "clear" => {
                persistence::clear(&self.db).map_err(err)?;
                self.history.clear();
            }
            "refresh" => {
                self.restart = true;
                self.wake();
            }
            _ if self.installing || self.busy || self.prompt.is_some() => return Err("busy".into()),
            "rename" => {
                let name = data["name"].as_str().unwrap_or("").trim();
                if !valid(name) {
                    return Err("name_invalid".into());
                }
                self.draft(|d| d.name = name.to_owned())?;
                self.restart = true;
                self.wake();
            }
            #[cfg(windows)]
            "add" => self.add(serde_json::from_value(data["paths"].clone()).map_err(err)?)?,
            "remove" => {
                self.remove(target)?;
                self.journal.queue(self.draft.files.len());
            }
            "pair" | "send" => {
                let sending = action == "send";
                if self
                    .peers
                    .iter()
                    .any(|p| p["id"] == target && p["forgetPending"] == true)
                {
                    return Err("forget_pending".into());
                }
                if !self
                    .peers
                    .iter()
                    .any(|p| p["id"] == target && p["paired"] == sending && p["online"] == true)
                {
                    self.journal.note(Code::Offline);
                    return Err("select_online".into());
                }
                if sending {
                    if self.draft.files.is_empty() {
                        return Err("select_files".into());
                    }
                    if let Some(file) = self.draft.files.iter().find(|f| f.missing()) {
                        self.journal.note(Code::SourceMissing);
                        return Err(format!("reselect:{}", file.name));
                    }
                }
                self.stage = "discovering";
                self.request = Some((target.into(), sending));
                self.begin_operation();
                self.journal
                    .note(if sending { Code::Send } else { Code::Pair });
                self.cancel = false;
                self.wake();
            }
            "auto" | "forget" => {
                let mut pin = [0u8; 32];
                hex::decode_to_slice(target, &mut pin).map_err(err)?;
                if !runtime.is_pinned(pin) {
                    return Err("unpaired_device".into());
                }
                if action == "forget" {
                    self.forget.request(pin).map_err(err)?;
                    for p in &mut self.peers {
                        if p["id"] == target {
                            p["forgetPending"] = true.into();
                            p["auto"] = false.into();
                        }
                    }
                    self.restart = true;
                    self.wake();
                } else {
                    if self.forget.pending(pin) {
                        return Err("forget_pending".into());
                    }
                    self.update_pref(target, |pref| pref.automatic = value)
                        .map_err(err)?;
                    for p in &mut self.peers {
                        if p["id"] == target {
                            p["auto"] = value.into()
                        }
                    }
                    return Ok(());
                }
            }
            _ => return Err("operation_unknown".into()),
        }
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod view_tests {
    use super::*;

    #[test]
    fn only_the_current_receipt_can_be_acknowledged() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = PeerRuntime::open(dir.path().join("peer")).unwrap();
        let mut model = Model::load(dir.path()).unwrap();
        assert_eq!(model.snapshot()["transfer"], json!({"kind":"idle"}));
        model.begin_operation();
        let running = model.snapshot()["transfer"].clone();
        assert_eq!(running["kind"], "running");
        assert_eq!(running["id"], model.operation_id);
        assert_eq!(running["canCancel"], true);
        assert!(running["active"].is_null());
        model.ask(json!({"kind":"receive"}));
        let prompt = model.prompt.clone().unwrap();
        model
            .act("cancel", json!({"id":running["id"]}), &runtime)
            .unwrap();
        assert!(model.snapshot()["prompt"].is_null());
        assert!(
            model
                .act(
                    "respond",
                    json!({"id":prompt["id"],"value":"yes"}),
                    &runtime
                )
                .is_err()
        );
        assert_eq!(model.response.as_deref(), Some("no"));
        assert_eq!(model.snapshot()["transfer"]["canCancel"], false);

        // The final publication can win a cancellation race. The receipt is
        // exposed when the exchange finishes, independently of a log warning.
        model.complete_transfer("old", "pc", true, 1);
        let in_flight = model.snapshot();
        assert!(in_flight["transfer"].get("completion").is_none());
        model.busy = false;
        model.error = Some("history_failed".into());
        let old = model.snapshot()["transfer"]["completion"].clone();
        assert_eq!(old["name"], "old");
        model.complete_transfer("new", "pc", true, 1);
        model
            .act("dismissCompletion", json!({"id":old["id"]}), &runtime)
            .unwrap();
        let current = model.snapshot()["transfer"].clone();
        assert_eq!(current["kind"], "completed");
        assert_eq!(current["completion"]["name"], "new");
        model
            .act(
                "dismissCompletion",
                json!({"id":current["completion"]["id"]}),
                &runtime,
            )
            .unwrap();
        assert_eq!(model.snapshot()["transfer"], json!({"kind":"idle"}));
        assert!(model.error.is_some());
    }

    #[test]
    fn only_a_successful_new_selection_replaces_the_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = Model::load(dir.path()).unwrap();
        model.complete_transfer("book", "pc", false, 1);
        model.add(vec![]).unwrap();
        let path = dir.path().join("next.txt");
        assert!(model.add(vec![path.clone()]).is_err());
        assert_eq!(model.snapshot()["transfer"]["kind"], "completed");
        fs::write(&path, "data").unwrap();
        model.add(vec![path]).unwrap();
        assert_eq!(model.snapshot()["transfer"]["kind"], "idle");
    }
}
