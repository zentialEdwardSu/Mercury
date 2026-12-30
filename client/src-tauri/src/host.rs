//! Shared Tauri model. Only metadata and opaque IDs reach the WebView.
#[cfg(target_os = "android")]
#[path = "android/mod.rs"]
pub(crate) mod android;
#[cfg(windows)]
#[path = "desktop/mod.rs"]
pub(crate) mod desktop;
#[path = "diagnostics.rs"]
pub(crate) mod diagnostics;
#[cfg(windows)]
#[path = "desktop/mi.rs"]
mod mi;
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

#[path = "tasks.rs"]
mod tasks;
use tasks::{Live, Operation};
#[path = "folders.rs"]
mod folders;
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
fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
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
            if self.name.ends_with('/') {
                !m.is_dir() || modified(&m) != self.modified
            } else {
                !m.is_file() || m.len() != self.size || modified(&m) != self.modified
            }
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
fn route_label(path: peer_runtime::PathKind) -> &'static str {
    match path {
        peer_runtime::PathKind::Lan => "lan",
        peer_runtime::PathKind::DirectWifi | peer_runtime::PathKind::Hotspot => "direct",
        peer_runtime::PathKind::Bluetooth => "bluetooth",
        peer_runtime::PathKind::Usb => "usb",
    }
}

fn carrier_label(carrier: peer_runtime::Carrier) -> &'static str {
    match carrier {
        peer_runtime::Carrier::Quic => "quic",
        peer_runtime::Carrier::Tcp => "tcp",
        peer_runtime::Carrier::Rfcomm => "rfcomm",
        _ => "other",
    }
}

fn route_rank(path: peer_runtime::PathKind) -> u8 {
    match path {
        peer_runtime::PathKind::Lan => 3,
        peer_runtime::PathKind::DirectWifi | peer_runtime::PathKind::Hotspot => 2,
        peer_runtime::PathKind::Bluetooth => 1,
        peer_runtime::PathKind::Usb => 0,
    }
}

fn upgrade_views(live: &Live) -> Vec<Value> {
    let mut paths: Vec<peer_runtime::PathKind> = live
        .upgrade_candidates
        .iter()
        .map(|c| c.path)
        .filter(|&p| route_rank(p) > route_rank(live.route))
        .collect();
    paths.sort_by_key(|&p| std::cmp::Reverse(route_rank(p)));
    paths.dedup();
    paths
        .into_iter()
        .map(|path| json!({"path": route_label(path)}))
        .collect()
}

fn copyable(v: &Value) -> bool {
    v["directory"] != true
        && v["incoming"] == true
        && v["status"] == "received"
        && v["name"]
            .as_str()
            .and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(_, ext)| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "txt" | "png" | "jpeg" | "jpg" | "bmp" | "gif" | "webp"
                )
            })
}
struct Model {
    journal: Journal,
    changed: tokio::sync::watch::Sender<()>,
    view_changed: tokio::sync::watch::Sender<u64>,
    #[cfg(all(test, windows))]
    probe_lan: Option<peer_runtime::ConnectedPeer>,
    view_revision: u64,
    wake_blocking: Arc<Condvar>,
    root: PathBuf,
    db: SqliteStore,
    draft: Draft,
    preferences: BTreeMap<String, Preference>,
    forget: mercury_core::ForgetQueue,
    history: Vec<Value>,
    #[cfg(windows)]
    open_after: bool,
    #[cfg(windows)]
    mi: mi::MiShare,
    current: Operation,
    jobs: BTreeMap<String, Operation>,
    queue: std::collections::VecDeque<Operation>,
    live: BTreeMap<String, Live>,
    lan_peers: std::collections::BTreeSet<String>,
    completions: Vec<Value>,
    failures: Vec<Value>,
    deferred: BTreeMap<String, Item>,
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
    recovery: mercury_core::Recovery,
    #[cfg(target_os = "android")]
    wifi_issue: Option<String>,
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
            #[cfg(windows)]
            mi: mi::MiShare::load(&db)?,
            current: Operation::idle(),
            jobs: Default::default(),
            queue: Default::default(),
            live: Default::default(),
            lan_peers: Default::default(),
            completions: vec![],
            failures: vec![],
            deferred: BTreeMap::new(),
            last_seen: BTreeMap::new(),
            peers: vec![],
            restart: false,
            recovery: mercury_core::Recovery::default(),
            #[cfg(target_os = "android")]
            wifi_issue: None,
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
            self.defer_cleanup(item.clone());
        }
        self.remember(receipt);
    }
    fn published(&mut self, p: mercury_core::Publication, peer: &str) {
        let directory = self
            .active
            .as_ref()
            .and_then(|a| a["name"].as_str())
            .is_some_and(|name| name.ends_with('/'));
        self.append(json!({"id":id(),"time":millis(),"name":p.name,"size":p.size,
            "peer":peer,"incoming":true,"status":"received","uri":p.uri,"folder":true,"directory":directory,"deletable":!directory,"shareable":!directory}));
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
        for panel in &mut self.completions {
            if let Some(files) = panel["files"].as_array_mut() {
                files.retain(|v| v["id"] != target);
            }
        }
        self.completions
            .retain(|v| v["files"].as_array().is_some_and(|files| !files.is_empty()));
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
        let files = std::mem::take(&mut self.receipts);
        let receipt = json!({"id":id(),"name":name,"peer":peer,"incoming":incoming,"files":files,"total":count});
        self.completions.push(receipt);
        self.total = 0;
        self.size = 0;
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
        if matches!(value["status"].as_str(), Some("sent" | "received")) {
            self.receipts.push(
                json!({"id":value["id"],"name":value["name"],"size":value["size"],
            "peer":value["peer"],"incoming":value["incoming"],"folder":value["folder"]==true,
            "copyable":copyable(&value)}),
            );
        }
        self.history.insert(0, value);
    }
    fn retain_failure(&mut self, active: &Value, message: &str) {
        if self.cancel || self.stopping || active["name"].as_str().is_none_or(str::is_empty) {
            return;
        }
        let mut row = self.current.task();
        if row["active"].is_null() {
            row["active"] = active.clone();
        }
        row["active"]["phase"] = "failed".into();
        row["canResume"] = false.into();
        row["canPause"] = false.into();
        row["canCancel"] = true.into();
        row["canRetry"] = false.into();
        row["error"] = message.into();
        row["stage"] = "failed".into();
        self.failures.retain(|f| f["id"] != row["id"]);
        self.failures.push(row);
    }
    fn snapshot(&mut self) -> Value {
        // Order replies by the point where the host reads the model. IPC
        // replies can reach the webview in a different order.
        self.view_revision += 1;
        let files: Vec<_> = self
            .draft
            .files
            .iter()
            .map(|f| json!({"id":f.id,"name":f.display_name(),"size":f.size,"missing":f.missing()}))
            .collect();
        let history: Vec<_> = self
            .history
            .iter()
            .cloned()
            .map(|mut v| {
                v["copyable"] = copyable(&v).into();
                if let Some(m) = v.as_object_mut() {
                    m.remove("storedPath");
                    m.remove("stamp");
                    m.remove("uri");
                }
                v
            })
            .collect();
        let tasks: Vec<_> = self
            .operations()
            .filter(|o| o.busy && !o.closing)
            .map(|op| {
                let mut row = op.task();
                #[cfg(windows)]
                if op.target.starts_with("mi:") {
                    row["route"] = "lan".into();
                }
                if let Some(live) = self.live.get(&op.target) {
                    row["peerId"] = op.target.clone().into();
                    row["route"] = route_label(live.route).into();
                    row["carrier"] = carrier_label(live.carrier).into();
                    let upgrades = upgrade_views(live);
                    if !upgrades.is_empty() {
                        row["upgradeCandidates"] = upgrades.into();
                    }
                }
                row
            })
            .chain(self.failures.iter().cloned())
            .collect();
        let snapshot = json!({"revision":self.view_revision,"tasks":tasks,"completions":self.completions,"android":cfg!(target_os="android"),
            "name":self.draft.name,"files":files,"peers":self.peers,"history":history,
            "prompt":self.pending_prompt(),"error":self.error});
        #[cfg(windows)]
        let snapshot = self.mi.extend_snapshot(snapshot);
        snapshot
    }

    fn notify_view(&mut self) {
        self.collect_payloads();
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
        if (self.in_tray || p["kind"] == "receive")
            && let Some(app) = &self.attention
        {
            desktop::tray::pending(app, p["id"].as_str().unwrap().to_owned());
        }
        self.prompt = Some(p);
        self.wake();
        self.notify_view();
    }
    #[cfg(windows)]
    fn can_drop(&self) -> bool {
        !self.stopping && !self.installing && self.pending_prompt().is_none()
    }
    #[cfg(windows)]
    fn add_items(&mut self, items: Vec<Item>) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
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
        Ok(())
    }
    #[cfg(windows)]
    fn add(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let items =
            folders::expand(paths).inspect_err(|_| self.journal.note(Code::ImportFailed))?;
        self.add_items(items)
    }
    #[cfg(windows)]
    fn drop_paths(ui: &Shared, paths: Vec<PathBuf>) {
        if paths.is_empty() || !ui.lock().unwrap().can_drop() {
            return;
        }
        let expanded = folders::expand(paths);
        let mut model = ui.lock().unwrap();
        if !model.can_drop() {
            return;
        }
        model.error = None;
        match expanded {
            Ok(items) => {
                if let Err(error) = model.add_items(items) {
                    model.error = Some(error);
                }
            }
            Err(error) => {
                model.journal.note(Code::ImportFailed);
                model.error = Some(error);
            }
        }
        model.notify_view();
    }
    fn remove(&mut self, target: &str) -> Result<()> {
        #[cfg(target_os = "android")]
        {
            if let Some(file) = self.draft.files.iter().find(|f| f.id == target).cloned() {
                persistence::withdraw(&self.db, target).map_err(err)?;
                self.draft.files.retain(|f| f.id != target);
                self.defer_cleanup(file);
            }
            Ok(())
        }
        #[cfg(windows)]
        {
            let removed = self.draft.files.iter().find(|f| f.id == target).cloned();
            self.draft(|d| d.files.retain(|f| f.id != target))?;
            if let Some(item) = removed {
                self.defer_cleanup(item);
            }
            Ok(())
        }
    }
    fn act(&mut self, action: &str, data: Value, runtime: &PeerRuntime) -> Result<()> {
        let target = data["id"].as_str().unwrap_or("");
        let value = data["value"].as_bool().unwrap_or(false);
        match action {
            "snapshot" => {}
            "foreground" => self.set_foreground(value),
            #[cfg(windows)]
            "openFolder" | "deleteReceived" | "openReceived" | "copyReceived" => {
                self.received_action(target, action)?
            }
            "dismiss" => self.error = None,
            "dismissCompletion" => self.completions.retain(|v| v["id"] != target),
            "pause" | "resume" | "retry" | "cancel" => self.task_action(action, target)?,
            "endSession" => {
                let live = self
                    .live
                    .get_mut(target)
                    .filter(|l| l.temporary)
                    .ok_or("request_invalid")?;
                live.end = true;
                self.wake();
            }
            "upgradeRoute" => {
                let path = match data["path"].as_str() {
                    Some("lan") => peer_runtime::PathKind::Lan,
                    Some("direct") => peer_runtime::PathKind::DirectWifi,
                    _ => return Err("request_invalid".into()),
                };
                let live = self
                    .live
                    .get(target)
                    .filter(|l| !l.end)
                    .ok_or("request_invalid")?;
                if route_rank(path) <= route_rank(live.route)
                    || !live.upgrade_candidates.iter().any(|c| c.path == path)
                {
                    return Err("request_invalid".into());
                }
                let tx = live.upgrade_tx.as_ref().ok_or("request_invalid")?;
                tx.try_send(peer_runtime::LinkSelection::new(path))
                    .map_err(|_| "busy")?;
            }
            "respond" => {
                if let Some(job) = self
                    .jobs
                    .values_mut()
                    .find(|job| job.prompt.as_ref().is_some_and(|p| p["id"] == target))
                {
                    job.prompt = None;
                    job.response = Some(data["value"].as_str().unwrap_or("no").into());
                    self.wake();
                    return Ok(());
                }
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
                self.completions.clear();
            }
            "refresh" => {
                #[cfg(windows)]
                {
                    self.mi.refresh = true;
                }
                self.restart = true;
                self.wake();
            }
            _ if self.installing => return Err("busy".into()),
            #[cfg(windows)]
            "setMiShare" => self.set_mi_share(value)?,
            "addContent" => self.add_content(&data)?,
            "pair" | "send" | "invite" => {
                self.reserve(target, action == "send", action == "invite")?
            }
            "forget"
                if self.live.contains_key(target)
                    || self.operations().any(|o| o.busy && o.target == target) =>
            {
                return Err("busy".into());
            }
            "rename" => {
                let name = data["name"].as_str().unwrap_or("").trim();
                if !valid(name) {
                    return Err("name_invalid".into());
                }
                self.draft(|d| d.name = name.to_owned())?;
                self.restart = true;
                self.wake();
            }
            "remove" => {
                self.remove(target)?;
                self.journal.queue(self.draft.files.len());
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
        assert_eq!(model.snapshot()["tasks"], json!([]));
        model.begin_operation();
        let running = model.snapshot()["tasks"][0].clone();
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
        assert_eq!(model.snapshot()["tasks"][0]["canCancel"], false);

        // The final publication can win a cancellation race. The receipt is
        // exposed when the exchange finishes, independently of a log warning.
        model.complete_transfer("old", "pc", true, 1);
        let in_flight = model.snapshot();
        assert!(in_flight["completions"].as_array().unwrap().len() == 1);
        model.busy = false;
        model.error = Some("history_failed".into());
        let old = model.snapshot()["completions"][0].clone();
        assert_eq!(old["name"], "old");
        model.complete_transfer("new", "pc", true, 1);
        model
            .act("dismissCompletion", json!({"id":old["id"]}), &runtime)
            .unwrap();
        let current = model.snapshot()["completions"][0].clone();
        assert_eq!(current["name"], "new");
        model
            .act("dismissCompletion", json!({"id":current["id"]}), &runtime)
            .unwrap();
        assert_eq!(model.snapshot()["tasks"], json!([]));
        assert!(model.error.is_some());
    }

    #[test]
    fn a_new_selection_preserves_the_gallery() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = Model::load(dir.path()).unwrap();
        model.complete_transfer("book", "pc", false, 1);
        model.add(vec![]).unwrap();
        let path = dir.path().join("next.txt");
        assert!(model.add(vec![path.clone()]).is_err());
        assert_eq!(model.snapshot()["completions"][0]["name"], "book");
        fs::write(&path, "data").unwrap();
        model.add(vec![path]).unwrap();
        assert_eq!(model.snapshot()["completions"][0]["name"], "book");
    }

    #[test]
    fn windows_drop_is_native_only_and_never_accepts_webview_paths() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = PeerRuntime::open(dir.path().join("peer")).unwrap();
        let ui = Arc::new(Mutex::new(Model::load(dir.path()).unwrap()));
        let file = dir.path().join("dropped.txt");
        fs::write(&file, "payload").unwrap();

        assert_eq!(
            ui.lock()
                .unwrap()
                .act("add", json!({"paths": [file]}), &runtime),
            Err("operation_unknown".into())
        );
        assert!(ui.lock().unwrap().draft.files.is_empty());

        ui.lock().unwrap().ask(json!({"kind": "confirm"}));
        let rev_before = ui.lock().unwrap().view_revision;
        Model::drop_paths(&ui, vec![file.clone()]);
        assert!(ui.lock().unwrap().draft.files.is_empty());
        assert_eq!(ui.lock().unwrap().view_revision, rev_before);

        ui.lock().unwrap().prompt = None;
        let missing = dir.path().join("missing.txt");
        Model::drop_paths(&ui, vec![missing]);
        {
            let m = ui.lock().unwrap();
            assert!(m.draft.files.is_empty());
            assert!(m.error.is_some());
            assert!(m.view_revision > rev_before);
        }

        let rev_after_err = ui.lock().unwrap().view_revision;
        Model::drop_paths(&ui, vec![file.clone()]);
        {
            let m = ui.lock().unwrap();
            assert_eq!(m.draft.files.len(), 1);
            assert_eq!(m.draft.files[0].path, file);
            assert!(m.error.is_none());
            assert!(m.view_revision > rev_after_err);
        }
    }

    #[test]
    fn route_upgrade_only_allows_higher_priority_authorized_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = PeerRuntime::open(dir.path().join("peer")).unwrap();
        let mut model = Model::load(dir.path()).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        model.live.insert(
            "peer-1".into(),
            Live {
                name: "Phone".into(),
                temporary: false,
                direct: false,
                end: false,
                route: peer_runtime::PathKind::Bluetooth,
                carrier: peer_runtime::Carrier::Rfcomm,
                upgrade_candidates: vec![
                    peer_runtime::LinkSelection::exact(
                        peer_runtime::PathKind::Bluetooth,
                        peer_runtime::Carrier::Rfcomm,
                    ),
                    peer_runtime::LinkSelection::exact(
                        peer_runtime::PathKind::Lan,
                        peer_runtime::Carrier::Quic,
                    ),
                    peer_runtime::LinkSelection::exact(
                        peer_runtime::PathKind::Lan,
                        peer_runtime::Carrier::Tcp,
                    ),
                ],
                upgrade_tx: Some(tx),
                lan_tx: None,
            },
        );
        model.jobs.insert(
            "out/peer-1".into(),
            Operation {
                target: "peer-1".into(),
                busy: true,
                active: Some(json!({"name":"a.pdf","peer":"Phone","bytes":1,"size":10,"incoming":false,"phase":"sending","index":1,"count":1})),
                ..Operation::idle()
            },
        );
        let snap = model.snapshot();
        assert_eq!(snap["tasks"][0]["route"], "bluetooth");
        assert_eq!(snap["tasks"][0]["carrier"], "rfcomm");
        assert_eq!(
            snap["tasks"][0]["upgradeCandidates"],
            json!([{"path": "lan"}])
        );

        // Reject unauthorized Direct Wi-Fi and invalid downgrade targets.
        assert!(
            model
                .act(
                    "upgradeRoute",
                    json!({"id": "peer-1", "path": "direct"}),
                    &runtime
                )
                .is_err()
        );
        assert!(
            model
                .act(
                    "upgradeRoute",
                    json!({"id": "peer-1", "path": "bluetooth"}),
                    &runtime
                )
                .is_err()
        );
        // Accept authorized LAN upgrade from Bluetooth fallback.
        model
            .act(
                "upgradeRoute",
                json!({"id": "peer-1", "path": "lan"}),
                &runtime,
            )
            .unwrap();
        assert_eq!(
            rx.try_recv().unwrap(),
            peer_runtime::LinkSelection::new(peer_runtime::PathKind::Lan)
        );
    }
}
