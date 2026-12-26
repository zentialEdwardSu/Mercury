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
const STORAGE_ERROR: &str = "诊断日志未能写入本机，可先导出当前记录";

macro_rules! events {
    ($($code:ident => $level:literal, $message:literal;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub(super) enum Code { $($code,)+ }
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
    Enabled => "info", "已开启诊断记录";
    Disabled => "info", "已暂停诊断记录";
    Launch => "info", "传输服务已启动";
    Queue => "info", "待发清单已更新";
    ImportFailed => "error", "文件导入失败，请检查文件访问权限和本机空间";
    QueueFailed => "error", "文件已送达，但待发清单更新失败";
    SourceMissing => "warning", "待发文件已不可用，请重新选择";
    Pair => "info", "开始配对";
    Paired => "success", "配对成功，已验证设备身份";
    Automatic => "info", "按设备设置自动接收";
    Declined => "info", "当前状态不允许接收，已拒绝请求";
    Send => "info", "已请求发送";
    Incoming => "info", "收到连接请求";
    Dial => "info", "正在建立连接";
    LanCandidate => "info", "通过局域网发现对端";
    BleCandidate => "info", "通过低功耗蓝牙发现对端";
    Handoff => "info", "正在协商 Wi-Fi Direct";
    DirectOwner => "info", "本机将创建 Wi-Fi Direct 组";
    DirectClient => "info", "本机将加入 Wi-Fi Direct 组";
    WifiOn => "info", "Android Wi-Fi 已开启";
    WifiOff => "info", "Android Wi-Fi 未开启";
    WifiStarting => "info", "Android Wi-Fi 正在开启";
    WifiUnknown => "warning", "未能读取 Android Wi-Fi 开关状态";
    WifiPanel => "info", "已打开系统 Wi-Fi 设置，等待开启";
    DirectWaiting => "info", "等待 Android Wi-Fi Direct 服务就绪";
    DirectConsent => "info", "等待本机确认调整无线连接";
    DirectAllowed => "info", "本机已同意调整无线连接";
    DirectPreparing => "info", "正在配置 Wi-Fi Direct 网络";
    DirectPrepared => "info", "Wi-Fi Direct 接口已就绪，等待连接对端";
    DirectCheckFailed => "error", "Wi-Fi Direct 检查未通过";
    DirectSetupFailed => "error", "Wi-Fi Direct 网络配置失败";
    DiscoveryFailed => "error", "设备发现失败";
    HandshakeFailed => "error", "Mercury 协议握手失败";
    TransferError => "error", "传输错误";
    CleanupFailed => "error", "连接清理失败";
    WifiStatus => "info", "Android 无线状态";
    WifiStatusFailed => "warning", "读取 Android 无线状态失败";
    Lan => "info", "已建立局域网连接";
    Direct => "info", "已建立 Wi-Fi Direct 连接";
    Verified => "info", "对端身份已验证";
    Ready => "info", "协议握手完成";
    Preparing => "info", "正在准备待发文件";
    Waiting => "info", "等待对方确认接收";
    Negotiating => "info", "批次已获准，正在协商单个文件传输";
    Approval => "info", "等待本机确认接收";
    Accepted => "info", "已同意接收";
    Opening => "info", "正在建立数据通道";
    Sending => "info", "开始发送文件数据";
    Receiving => "info", "开始接收文件数据";
    Verify => "info", "正在校验并保存";
    Receipt => "info", "已发送结束信号，等待保存回执";
    Sent => "success", "已收到文件保存回执";
    Saved => "success", "文件已保存";
    SendDone => "success", "发送完成";
    ReceiveDone => "success", "接收完成";
    Cancel => "info", "已请求取消";
    Cancelled => "info", "传输已取消";
    Rejected => "info", "接收请求被拒绝";
    LeaseLost => "warning", "当前网络连接已失效，SDK 已通知断线";
    InterfaceLost => "warning", "系统通知直连接口或绑定地址已失效";
    GroupLost => "warning", "系统通知直连组或已连接成员离开";
    Silent => "warning", "连续 30 秒未收到对端活动，已触发保活超时";
    Interrupted => "warning", "连接中断，保留断点等待重连";
    Failed => "error", "本次传输未完成";
    Teardown => "warning", "对方已保存文件，回执通道关闭异常";
    Recovery => "info", "正在重连原局域网设备";
    Resume => "info", "断点已核验，从确认位置继续传输";
    ResumeUnavailable => "warning", "对端没有可用断点，请先核对收件记录";
    Unknown => "warning", "保存结果未确认，重发前请核对收件记录";
    Expired => "warning", "等待操作超时";
    Space => "error", "接收端存储空间不足";
    Mismatch => "error", "文件内容或清单校验失败";
    Offline => "warning", "未发现所选设备";
    NoNetwork => "error", "没有可用的网络，请检查局域网、蓝牙和 Wi-Fi Direct";
    ConnectFailed => "error", "未能建立连接";
    SdkFailure => "error", "连接 SDK 返回错误";
    Identity => "error", "对端身份与配对记录不符";
    Version => "error", "协议握手失败，请核对双方版本";
    Exhausted => "error", "重连未成功，已保留待发文件";
    Closing => "info", "正在释放连接";
    Restored => "success", "原 Wi-Fi 连接已恢复";
    Cleanup => "error", "未确认网络已恢复，请检查当前连接";
    Closed => "info", "连接资源已释放";
    History => "error", "传输记录写入失败";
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
            _ => return Err("未知日志操作".into()),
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
    let mut text = String::from("\u{feff}Mercury 传输诊断\r\n");
    let mut events = String::new();
    let version = env!("CARGO_PKG_VERSION");
    let platform = std::env::consts::OS;
    let _ = writeln!(
        text,
        "{version} / {platform}    共 {} 条记录，时间为 UTC。任务耗时从开始操作起计算。\r",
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
            let _ = write!(text, "任务 #{task} +{ms} ms  ");
        }
        text.push_str(msg);
        let m = e.metrics;
        if let Some(n) = m.count {
            let _ = write!(text, "  共 {n} 个文件");
        }
        if let Some(n) = m.index {
            let _ = write!(text, "  第 {n} 个");
        }
        if let Some(n) = m.attempt {
            let _ = write!(text, "  第 {n} 次");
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
    let meta=json!({"schema":2,"platform":platform,"version":version,"architecture":std::env::consts::ARCH,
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
        .map_err(|_| "无法生成日志包")?;
    }
    zip.close().await.map_err(|_| "无法生成日志包".into())
}

pub(super) async fn export(ui: &Shared) -> super::Result<(Vec<u8>, usize)> {
    let (book, _) = snapshot(ui);
    if book.entries.is_empty() {
        return Err("暂无可导出的日志".into());
    }
    Ok((bundle(&book).await?, book.entries.len()))
}

pub(super) fn write_archive(mut file: impl Write, bytes: &[u8]) -> super::Result<()> {
    file.write_all(bytes)
        .and_then(|_| file.flush())
        .map_err(|_| "日志包写入失败，请检查空间和权限".into())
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
    let (bytes, records) = export(&ui).await?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(target) = app
            .dialog()
            .file()
            .set_title("导出诊断日志")
            .set_file_name(format!("Mercury-logs-{}.zip", millis()))
            .add_filter("ZIP", &["zip"])
            .blocking_save_file()
        else {
            return Ok(json!({"saved":false}));
        };
        #[cfg(windows)]
        let file = std::fs::File::create(target.into_path().map_err(|_| "无法读取保存位置")?);
        #[cfg(target_os = "android")]
        let file = {
            use tauri_plugin_fs::{FsExt, OpenOptions};
            let mut options = OpenOptions::new();
            options.write(true).truncate(true);
            app.fs().open(target, options)
        };
        write_archive(file.map_err(|_| "无法打开日志保存位置")?, &bytes)?;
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
        assert_eq!(state["entries"][1]["message"], "未能建立连接");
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
            m.history("secret.pdf", 100, "private-name", false, "已取消");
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
                assert_eq!(events[4]["message"], "发送完成");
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
