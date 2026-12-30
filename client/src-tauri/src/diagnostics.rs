//! Native, opt-in diagnostics. Keep original errors separate from UI labels.
use super::{Shared, SqliteStore, millis};
use async_zip::{Compression, ZipEntryBuilder, base::write::ZipFileWriter};
use mercury_core::database::sql::{self, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io;
use std::{
    collections::VecDeque,
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};
use tauri_plugin_dialog::DialogExt;

#[path = "diagnostics/failure.rs"]
mod failure;
pub(super) use failure::Failure;

const LIMIT: usize = 500;
const STORAGE_ERROR: &str = "log_storage_failed";

macro_rules! events {
    ($($code:ident => $level:literal, $message:literal;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub(super) enum Code { $($code,)+ }
        #[test]
        fn diagnostic_labels_are_english_in_every_locale() {
            $(assert!(Code::$code.label().1.is_ascii(), "{}", stringify!($code));)+
        }
        impl Code {
            fn key(self) -> &'static str {
                match self { $(Self::$code => stringify!($code),)+ }
            }
            fn from_key(s: &str) -> sql::Result<Self> {
                match s { $(stringify!($code) => Ok(Self::$code),)+ _ => Err(sql::Error::InvalidQuery) }
            }
            fn label(self) -> (&'static str, &'static str) {
                match self { $(Self::$code => ($level, $message),)+ }
            }
        }
    }
}
events! {
    Enabled => "info", "Diagnostic logging enabled";
    Disabled => "info", "Diagnostic logging paused";
    Launch => "info", "Transfer service started";
    Queue => "info", "Send queue updated";
    ImportFailed => "error", "File import failed. Check file permissions and free space.";
    QueueFailed => "error", "File delivered but the send queue could not be updated";
    SourceMissing => "warning", "Source file unavailable. Select it again.";
    Pair => "info", "Pairing started";
    Paired => "success", "Paired and verified device identity";
    Automatic => "info", "Automatically accepted transfer from a trusted device";
    Declined => "info", "Rejected request because the receiver is unavailable";
    Send => "info", "Send requested";
    Incoming => "info", "Incoming connection";
    MiListening => "info", "Xiaomi Share receiver ready";
    MiConnected => "info", "Xiaomi Share peer connected";
    MiApproval => "info", "Xiaomi Share request waiting for local approval";
    Dial => "info", "Connecting";
    SourceReady => "info", "Discovery source ready";
    SourceUnavailable => "warning", "Discovery source unavailable";
    SessionReady => "info", "Temporary session established";
    LanCandidate => "info", "Discovered peer over LAN";
    BleCandidate => "info", "Discovered peer over Bluetooth LE";
    ClassicCandidate => "info", "Discovered peer over Classic Bluetooth";
    Handoff => "info", "Negotiating Wi-Fi Direct";
    DirectOwner => "info", "Creating a Wi-Fi Direct group";
    DirectClient => "info", "Joining a Wi-Fi Direct group";
    WifiOn => "info", "Android Wi-Fi is on";
    WifiOff => "info", "Android Wi-Fi is off";
    WifiStarting => "info", "Android Wi-Fi is starting";
    WifiUnknown => "warning", "Could not read Android Wi-Fi state";
    WifiPanel => "info", "Opened Wi-Fi settings. Waiting for Wi-Fi.";
    DirectWaiting => "info", "Waiting for Android Wi-Fi Direct";
    DirectConsent => "info", "Waiting for local approval to change networks";
    DirectAllowed => "info", "Network change approved";
    DirectPreparing => "info", "Configuring Wi-Fi Direct";
    DirectPrepared => "info", "Wi-Fi Direct ready. Waiting for peer.";
    DirectCheckFailed => "error", "Wi-Fi Direct check failed";
    DirectSetupFailed => "error", "Wi-Fi Direct setup failed";
    DiscoveryFailed => "error", "Device discovery failed";
    PeerNameSaveFailed => "warning", "Could not save the paired device name";
    HandshakeFailed => "error", "Mercury protocol handshake failed";
    TransferError => "error", "Transfer error";
    CleanupFailed => "error", "Connection cleanup failed";
    WifiStatus => "info", "Android wireless state";
    WifiStatusFailed => "warning", "Could not read Android wireless state";
    Lan => "info", "LAN connected";
    Direct => "info", "Wi-Fi Direct connected";
    Bluetooth => "info", "Classic Bluetooth connected";
    RouteUpgraded => "success", "Switched active transfer route";
    RouteFallback => "warning", "Active transfer route changed during recovery";
    RouteUpgradeFailed => "warning", "Could not switch transfer route";
    Verified => "info", "Peer identity verified";
    Ready => "info", "Protocol handshake complete";
    Preparing => "info", "Preparing files";
    Waiting => "info", "Waiting for peer approval";
    Negotiating => "info", "Batch approved. Negotiating file transfer.";
    Approval => "info", "Waiting for local approval to receive files";
    Accepted => "info", "Transfer accepted";
    Opening => "info", "Opening data channel";
    Sending => "info", "Started sending file data";
    Receiving => "info", "Started receiving file data";
    Verify => "info", "Verifying and saving";
    Receipt => "info", "End signal sent. Waiting for save receipt.";
    Sent => "success", "Save receipt received";
    Saved => "success", "File saved";
    SendDone => "success", "Send complete";
    ReceiveDone => "success", "Receive complete";
    Cancel => "info", "Cancellation requested";
    Cancelled => "info", "Transfer cancelled";
    Rejected => "info", "Transfer declined";
    LeaseLost => "warning", "SDK reported a lost network connection";
    InterfaceLost => "warning", "System reported the direct interface or bound address unavailable";
    GroupLost => "warning", "System reported that the direct group or a member disconnected";
    Silent => "warning", "Keepalive timed out after 30 seconds of peer inactivity";
    Interrupted => "warning", "Connection lost. Kept resume state for reconnection.";
    Failed => "error", "Transfer incomplete";
    Teardown => "warning", "Peer saved the file but the receipt channel closed unexpectedly";
    Recovery => "info", "Reconnecting to the previous LAN peer";
    Resume => "info", "Resuming transfer from verified offset";
    ResumeUnavailable => "warning", "No resume state on peer. Check received files.";
    Unknown => "warning", "Save unconfirmed. Check received files before retrying.";
    Expired => "warning", "Operation timed out";
    Space => "error", "Receiver out of space";
    Mismatch => "error", "File or manifest verification failed";
    Offline => "warning", "Selected device not found";
    NoNetwork => "error", "No network available. Check LAN, Bluetooth and Wi-Fi Direct.";
    ConnectFailed => "error", "Connection failed";
    SdkFailure => "error", "Connection SDK error";
    Identity => "error", "Peer identity differs from the pairing record";
    Version => "error", "Protocol handshake failed. Check application versions.";
    Exhausted => "error", "Reconnection failed. Queued files retained.";
    Closing => "info", "Releasing connection";
    Restored => "success", "Previous Wi-Fi connection restored";
    Cleanup => "error", "Network recovery unconfirmed. Check the current connection.";
    Closed => "info", "Connection resources released";
    History => "error", "Could not save transfer history";
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Metrics {
    pub bytes: Option<u64>,
    pub size: Option<u64>,
    pub count: Option<u64>,
    pub index: Option<u64>,
    pub attempt: Option<u8>,
}

impl Metrics {
    pub fn active(v: &Value) -> Self {
        Self {
            bytes: v["bytes"].as_u64(),
            size: v["size"].as_u64(),
            count: v["count"].as_u64(),
            index: v["index"].as_u64(),
            attempt: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    seq: u64,
    time: u64,
    task: Option<u64>,
    elapsed_ms: Option<u64>,
    code: Code,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure: Option<Failure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(flatten)]
    metrics: Metrics,
}
impl Entry {
    fn view(&self) -> Value {
        let (level, message) = self.code.label();
        let mut data = json!(self);
        data["level"] = level.into();
        data["message"] = message.into();
        data
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Book {
    enabled: bool,
    sequence: u64,
    entries: VecDeque<Entry>,
}

#[path = "diagnostics/store.rs"]
mod store;

type Writer = mpsc::SyncSender<Option<mpsc::Sender<bool>>>;
pub(super) struct Journal {
    enabled: bool,
    book: Arc<Mutex<Book>>,
    failed: Arc<AtomicBool>,
    writer: Option<Writer>,
    task: Option<(u64, Instant)>,
    previous: Option<(Code, Option<u64>, Option<u64>)>,
    pub changed: tokio::sync::watch::Sender<()>,
}

impl Journal {
    pub fn open(db: SqliteStore) -> io::Result<Self> {
        let data = Book::load(&db)?;
        let enabled = data.enabled;
        let book = Arc::new(Mutex::new(data));
        let failed = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<Option<mpsc::Sender<bool>>>(1);
        let changed = tokio::sync::watch::channel(()).0;
        let writer = {
            let changed = changed.clone();
            let book = book.clone();
            let failed = failed.clone();
            std::thread::Builder::new()
                .name("mercury-diagnostics".into())
                .spawn(move || {
                    while let Ok(ack) = rx.recv() {
                        let snapshot = book.lock().unwrap().clone();
                        let ok = snapshot.save(&db).is_ok();
                        if failed.swap(!ok, Ordering::Relaxed) != !ok {
                            changed.send_replace(());
                        }
                        if let Some(ack) = ack {
                            let _ = ack.send(ok);
                        }
                    }
                })
                .ok()
                .map(|_| tx)
        };
        let mut journal = Self {
            enabled,
            book,
            failed,
            writer,
            task: None,
            previous: None,
            changed,
        };
        journal.note(Code::Launch);
        Ok(journal)
    }
    pub fn begin(&mut self) {
        self.previous = None;
        if self.enabled {
            self.task = Some((
                self.book.lock().unwrap().sequence.saturating_add(1),
                Instant::now(),
            ));
        }
    }
    pub fn end(&mut self) {
        self.task = None;
        self.previous = None;
    }
    pub fn note(&mut self, code: Code) {
        self.record(code, Metrics::default());
    }
    pub fn queue(&mut self, count: usize) {
        self.record(
            Code::Queue,
            Metrics {
                count: Some(count as u64),
                ..Default::default()
            },
        );
    }
    pub fn record(&mut self, code: Code, metrics: Metrics) {
        self.push(code, metrics, None, None);
    }
    pub fn detail(&mut self, code: Code, detail: String) {
        self.push(code, Metrics::default(), None, Some(detail));
    }
    pub fn failure(&mut self, code: Code, failure: Failure) {
        self.push(code, Metrics::default(), Some(failure), None);
    }
    pub fn capture(
        &mut self,
        code: Code,
        source: &'static str,
        error: &(dyn std::error::Error + 'static),
    ) {
        if self.enabled {
            self.failure(code, Failure::capture(source, error));
        }
    }
    fn push(
        &mut self,
        code: Code,
        metrics: Metrics,
        failure: Option<Failure>,
        detail: Option<String>,
    ) {
        if !self.enabled {
            return;
        }
        let mut book = self.book.lock().unwrap();
        book.sequence = book.sequence.saturating_add(1);
        let seq = book.sequence;
        if book.entries.len() == LIMIT {
            book.entries.pop_front();
        }
        book.entries.push_back(Entry {
            seq,
            time: millis(),
            task: self.task.map(|t| t.0),
            elapsed_ms: self.task.map(|t| t.1.elapsed().as_millis() as u64),
            code,
            failure,
            detail,
            metrics,
        });
        drop(book);
        // Coalesce pending writes. Neither the transfer nor a progress update waits for disk.
        if let Some(tx) = &self.writer {
            let _ = tx.try_send(None);
        }
        self.changed.send_replace(());
    }
    pub fn phase(&mut self, phase: &str, active: &Value) {
        if !self.enabled {
            return;
        }
        let code = match phase {
            "preparing" => Code::Preparing,
            "asking" => Code::Approval,
            "waiting" if active["incoming"] != true => Code::Waiting,
            "negotiatingFile" => Code::Negotiating,
            "openingPipe" => Code::Opening,
            "sending" => Code::Sending,
            "receiving" => Code::Receiving,
            "verifying" => Code::Verify,
            "awaitingReceipt" => Code::Receipt,
            _ => return,
        };
        let metrics = Metrics::active(active);
        let key = (code, metrics.index, metrics.count);
        if self.previous != Some(key) {
            self.previous = Some(key);
            self.record(code, metrics);
        }
    }
    fn configure(&mut self, action: &str) -> super::Result<Writer> {
        match action {
            "enable" if !self.enabled => {
                self.enabled = true;
                self.book.lock().unwrap().enabled = true;
                self.note(Code::Enabled);
            }
            "disable" if self.enabled => {
                self.note(Code::Disabled);
                self.enabled = false;
                self.book.lock().unwrap().enabled = false;
                self.end();
            }
            "clear" => {
                self.book.lock().unwrap().entries.clear();
                self.previous = None;
            }
            "enable" | "disable" => {}
            _ => return Err("unknown_log_action".into()),
        }
        self.writer.clone().ok_or_else(|| STORAGE_ERROR.into())
    }
}

fn snapshot(ui: &Shared) -> (Book, bool) {
    let (book, failed) = {
        let model = ui.lock().unwrap();
        let log = &model.journal;
        (
            log.book.clone(),
            log.writer.is_none() || log.failed.load(Ordering::Relaxed),
        )
    };
    let data = book.lock().unwrap().clone();
    (data, failed)
}

pub(super) fn settings(ui: &Shared, action: &str) -> super::Result<Value> {
    if action != "status" {
        let writer = ui.lock().unwrap().journal.configure(action)?;
        let (tx, rx) = mpsc::channel();
        if writer.send(Some(tx)).is_err() || rx.recv() != Ok(true) {
            return Err(STORAGE_ERROR.into());
        }
    }
    let (book, failed) = snapshot(ui);
    Ok(
        json!({"enabled":book.enabled,"storageError":failed,"limit":LIMIT,
        "entries":book.entries.iter().rev().map(Entry::view).collect::<Vec<_>>() }),
    )
}

async fn bundle(book: &Book) -> super::Result<Vec<u8>> {
    use std::fmt::Write as _;
    let product = env!("MERCURY_PRODUCT_NAME");
    let mut text = format!("\u{feff}{product} transfer diagnostics\r\n");
    let mut events = String::new();
    let version = env!("MERCURY_VERSION");
    let platform = std::env::consts::OS;
    let _ = writeln!(
        text,
        "{version} / {platform}    {} entries. Times in UTC. Elapsed time starts at the beginning of each task.\r",
        book.entries.len()
    );
    for e in &book.entries {
        let _ = writeln!(events, "{}", e.view());
        let stamp = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(e.time) * 1_000_000)
            .ok()
            .and_then(|t| {
                t.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            })
            .unwrap_or_default();
        let (level, msg) = e.code.label();
        let _ = write!(text, "\r\n{stamp}  [{level}] ");
        if let (Some(task), Some(ms)) = (e.task, e.elapsed_ms) {
            let _ = write!(text, "Task #{task} +{ms} ms  ");
        }
        text.push_str(msg);
        let m = e.metrics;
        if let Some(n) = m.count {
            let _ = write!(text, "  Files: {n}");
        }
        if let Some(n) = m.index {
            let _ = write!(text, "  File #{n}");
        }
        if let Some(n) = m.attempt {
            let _ = write!(text, "  Attempt #{n}");
        }
        if let Some(n) = m.bytes {
            let _ = write!(text, "  {n} B");
        }
        if let Some(n) = m.size {
            let _ = write!(text, " / {n} B");
        }
        if let Some(detail) = &e.detail {
            let _ = write!(text, "\r\n    {detail}");
        }
        if let Some(f) = &e.failure {
            let _ = write!(text, "\r\n    [{}] {}", f.source, f.message);
            if let Some(debug) = &f.debug {
                let _ = write!(text, "\r\n    debug={debug}");
            }
            for cause in &f.causes {
                let _ = write!(text, "\r\n    cause={cause}");
            }
            if let Some(kind) = &f.io_kind {
                let _ = write!(text, "  ioKind={kind}");
            }
            if let Some(code) = f.os_code {
                let _ = write!(text, "  osCode={code}");
            }
            if let Some(code) = f.peer_code {
                let _ = write!(text, "  peerCode={code}");
            }
        }
    }
    let meta=json!({"schema":2,"product":product,"platform":platform,"version":version,"architecture":std::env::consts::ARCH,
        "exportedAt":millis(),"records":book.entries.len(),"limit":LIMIT}).to_string();
    let mut zip = ZipFileWriter::new(Vec::new());
    for (name, data) in [
        ("report.txt", text),
        ("events.jsonl", events),
        ("environment.json", meta),
    ] {
        zip.write_entry_whole(
            ZipEntryBuilder::new(name.into(), Compression::Deflate),
            data.as_bytes(),
        )
        .await
        .map_err(|_| "log_archive_failed")?;
    }
    zip.close().await.map_err(|_| "log_archive_failed".into())
}

pub(super) async fn export(ui: &Shared) -> super::Result<(Vec<u8>, usize)> {
    let (book, _) = snapshot(ui);
    if book.entries.is_empty() {
        return Err("nothing_to_export".into());
    }
    Ok((bundle(&book).await?, book.entries.len()))
}

pub(super) fn write_archive(mut file: impl Write, bytes: &[u8]) -> super::Result<()> {
    file.write_all(bytes)
        .and_then(|_| file.flush())
        .map_err(|_| "log_write_failed".into())
}

// Cover archive creation, the native save dialog and the final write. A
// cancelled dialog or failed export must also unblock application updates.
struct LogExport(Shared);

impl LogExport {
    fn begin(ui: &Shared) -> super::Result<Self> {
        let mut model = ui.lock().unwrap();
        if model.installing || model.stopping || model.exporting_log {
            return Err("busy".into());
        }
        model.exporting_log = true;
        Ok(Self(ui.clone()))
    }
}

impl Drop for LogExport {
    fn drop(&mut self) {
        if let Ok(mut model) = self.0.lock() {
            model.exporting_log = false;
        }
    }
}

pub(crate) async fn command(app: tauri::AppHandle, action: String) -> super::Result<Value> {
    let handle = app.clone();
    let ui = tauri::async_runtime::spawn_blocking(move || -> super::Result<Shared> {
        #[cfg(windows)]
        {
            use tauri::Manager;
            Ok(handle.state::<super::Host>().shared.clone())
        }
        #[cfg(target_os = "android")]
        {
            Ok(super::android::host(&handle)?.shared.clone())
        }
    })
    .await
    .map_err(super::err)??;
    if action != "export" {
        return tauri::async_runtime::spawn_blocking(move || settings(&ui, &action))
            .await
            .map_err(super::err)?;
    }
    let guard = LogExport::begin(&ui)?;
    let (bytes, records) = export(&ui).await?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let Some(target) = app
            .dialog()
            .file()
            .set_title(crate::language::text(
                "Export diagnostic log",
                "导出诊断日志",
            ))
            .set_file_name(format!(
                "{}-logs-{}.zip",
                env!("MERCURY_PRODUCT_NAME"),
                millis()
            ))
            .add_filter("ZIP", &["zip"])
            .blocking_save_file()
        else {
            return Ok(json!({"saved":false}));
        };
        #[cfg(windows)]
        let file = std::fs::File::create(target.into_path().map_err(|_| "read_folder_failed")?);
        #[cfg(target_os = "android")]
        let file = {
            use tauri_plugin_fs::{FsExt, OpenOptions};
            let mut options = OpenOptions::new();
            options.write(true).truncate(true);
            app.fs().open(target, options)
        };
        write_archive(file.map_err(|_| "log_open_failed")?, &bytes)?;
        Ok(json!({"saved":true,"records":records}))
    })
    .await
    .map_err(super::err)?
}

#[cfg(test)]
mod tests {
    use super::super::Model;
    use super::*;
    use async_zip::base::read::mem::ZipFileReader;

    #[test]
    fn update_and_diagnostic_export_are_mutually_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        let ui = Arc::new(Mutex::new(
            Model::load_named(dir.path(), "test".into()).unwrap(),
        ));
        let guard = LogExport::begin(&ui).unwrap();
        assert!(LogExport::begin(&ui).is_err());
        assert!(!ui.lock().unwrap().set_installer_active(true));
        drop(guard);
        assert!(ui.lock().unwrap().set_installer_active(true));
        assert!(LogExport::begin(&ui).is_err());
    }

    #[tokio::test]
    async fn raw_errors_round_trip_without_replacing_existing_events() {
        let dir = tempfile::tempdir().unwrap();
        let load = || {
            Arc::new(Mutex::new(
                Model::load_named(dir.path(), "test".into()).unwrap(),
            ))
        };
        let ui = load();
        settings(&ui, "enable").unwrap();
        let rejected = peer_runtime::Error::SharedDial(Arc::new(peer_runtime::Error::Rejected {
            code: 71,
            message: "原样  192.0.2.1\nD:\\folder\\file.txt".into(),
        }));
        let system = std::io::Error::from_raw_os_error(10061);
        {
            let mut m = ui.lock().unwrap();
            m.begin_operation();
            m.journal.detail(Code::WifiOff, r#"{"wifi":"off"}"#.into());
            m.journal
                .capture(Code::DirectSetupFailed, "WirelessDriver::prepare", &system);
            m.journal
                .capture(Code::SdkFailure, "Discovery::connect", &rejected);
            m.journal.note(Code::ConnectFailed);
        }
        settings(&ui, "disable").unwrap();
        let ui = load();
        ui.lock()
            .unwrap()
            .journal
            .capture(Code::SdkFailure, "paused", &rejected);
        let state = settings(&ui, "status").unwrap();
        assert_eq!(state["entries"][1]["message"], "Connection failed");
        assert_eq!(
            state["entries"][2]["failure"]["message"],
            rejected.to_string()
        );
        let (bytes, count) = export(&ui).await.unwrap();
        assert_eq!(count, 6);
        let zip = ZipFileReader::new(bytes).await.unwrap();
        for idx in 0..2 {
            let mut buf = vec![];
            zip.reader_with_entry(idx)
                .await
                .unwrap()
                .read_to_end_checked(&mut buf)
                .await
                .unwrap();
            let body = String::from_utf8(buf).unwrap();
            if idx == 0 {
                assert!(body.contains(&rejected.to_string()));
                assert!(body.contains(&system.to_string()));
                assert!(body.contains("osCode=10061"));
            } else {
                let events: Vec<Value> = body
                    .lines()
                    .map(|s| serde_json::from_str(s).unwrap())
                    .collect();
                assert_eq!(events[1]["detail"], r#"{"wifi":"off"}"#);
                assert_eq!(events[2]["failure"]["osCode"], 10061);
                assert_eq!(events[3]["failure"]["source"], "Discovery::connect");
                assert_eq!(events[3]["failure"]["peerCode"], 71);
                assert_eq!(events[3]["failure"]["causes"][0], rejected.to_string());
                assert_eq!(events[3]["failure"]["debug"], format!("{rejected:?}"));
                assert_eq!(events[3]["task"], events[4]["task"]);
            }
        }
    }

    #[tokio::test]
    async fn paused_export_contains_only_typed_events_and_actual_completion() {
        let dir = tempfile::tempdir().unwrap();
        let load = || {
            Arc::new(Mutex::new(
                Model::load_named(dir.path(), "private-name".into()).unwrap(),
            ))
        };
        let ui = load();
        ui.lock().unwrap().journal.note(Code::Pair);
        assert!(snapshot(&ui).0.entries.is_empty());
        assert!(export(&ui).await.is_err());
        settings(&ui, "enable").unwrap();
        {
            let mut m = ui.lock().unwrap();
            m.begin_operation();
            m.journal.note(Code::Send);
            for bytes in 0..10 {
                m.journal.phase("sending", &json!({
                    "name":"secret.pdf","peer":"private-name","address":"192.0.2.1","pin":"777555",
                    "size":100,"index":1,"count":2,"bytes":bytes
                }));
            }
            m.history("secret.pdf", 100, "private-name", false, "cancelled");
            m.begin_operation();
            m.complete_transfer("secret.pdf", "private-name", false, 1);
            m.snapshot();
            m.snapshot();
        }
        settings(&ui, "disable").unwrap();
        ui.lock().unwrap().journal.note(Code::Dial);
        let book = snapshot(&ui).0;
        let codes: Vec<_> = book.entries.iter().map(|e| e.code).collect();
        assert_eq!(
            codes,
            [
                Code::Enabled,
                Code::Send,
                Code::Sending,
                Code::Cancelled,
                Code::SendDone,
                Code::Disabled
            ]
        );
        let (bytes, count) = export(&ui).await.unwrap();
        assert_eq!(count, codes.len());
        assert!(write_archive(&mut [0; 4][..], &bytes).is_err());
        let zip = ZipFileReader::new(bytes).await.unwrap();
        assert_eq!(zip.file().entries().len(), 3);
        for (idx, filename) in ["report.txt", "events.jsonl", "environment.json"]
            .iter()
            .enumerate()
        {
            assert_eq!(
                zip.file().entries()[idx].filename().as_str().unwrap(),
                *filename
            );
            let mut bytes = vec![];
            zip.reader_with_entry(idx)
                .await
                .unwrap()
                .read_to_end_checked(&mut bytes)
                .await
                .unwrap();
            let body = String::from_utf8(bytes).unwrap();
            assert!(body.trim_start_matches('\u{feff}').is_ascii());
            if *filename == "report.txt" {
                let product = env!("MERCURY_PRODUCT_NAME");
                assert!(body.starts_with(&format!("\u{feff}{product} transfer diagnostics\r\n")));
            } else if *filename == "environment.json" {
                let meta: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(meta["product"], env!("MERCURY_PRODUCT_NAME"));
                assert_eq!(meta["version"], env!("MERCURY_VERSION"));
            }
            for secret in ["secret.pdf", "private-name", "192.0.2.1", "777555"] {
                assert!(!body.contains(secret));
            }
            if idx == 1 {
                let events: Vec<Value> = body
                    .lines()
                    .map(|s| serde_json::from_str(s).unwrap())
                    .collect();
                assert_eq!(events.len(), codes.len());
                assert_eq!(events[2]["task"], events[1]["task"]);
                assert!(events[2]["elapsedMs"].is_number());
                assert_eq!(events[2]["index"], 1);
                assert_eq!(events[4]["message"], "Send complete");
            }
        }
        drop(ui);
        let ui = load();
        assert!(!snapshot(&ui).0.enabled);
        assert_eq!(snapshot(&ui).0.entries.len(), codes.len());
        settings(&ui, "clear").unwrap();
        assert!(snapshot(&load()).0.entries.is_empty());
    }

    #[test]
    fn ring_discards_oldest_and_flushes_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let ui = Arc::new(Mutex::new(
            Model::load_named(dir.path(), "test".into()).unwrap(),
        ));
        settings(&ui, "enable").unwrap();
        for _ in 0..LIMIT {
            ui.lock().unwrap().journal.note(Code::Handoff);
        }
        let state = settings(&ui, "disable").unwrap();
        assert_eq!(state["entries"][0]["code"], "disabled");
        let disk = Book::load(&SqliteStore::open(dir.path()).unwrap()).unwrap();
        assert_eq!(disk.entries.len(), LIMIT);
        assert_eq!(disk.entries[0].seq, 3);
        assert!(!disk.enabled);
    }
}
