use super::{App, HOME, TRANSFER_BUDGET, aliases, export, store};
use demo_core::Command;
use serde_json::json;
use std::{
    fs::File,
    io,
    path::Path,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;

#[cfg(test)]
#[path = "slow_export.rs"]
mod slow_export;

// Discovery rows expire and can be merged while the converter runs. Only
// resume the identity selected by the user, never a name or a saved row.
pub(super) struct Ready {
    product: export::Product,
    since: Instant,
}

pub(super) struct Tasks {
    pub worker: Option<JoinHandle<Result<export::Product, &'static str>>>,
    worker_name: Option<String>,
    stop: Arc<AtomicBool>,
    source: Option<export::Source>,
    target: Option<peer_runtime::PeerId>,
    warning: Option<export::Product>,
    pub ready: Option<Ready>,
    sending: Option<tempfile::TempDir>,
    pub selected: crate::documents::Draft,
    pub send_after_connect: Option<(peer_runtime::PeerId, u64)>,
    pub sending_draft: bool,
    pub outgoing: std::collections::VecDeque<store::Transfer>,
    pub active: Option<store::Transfer>,
    pub lease_started: Instant,
    pub share_check: Instant,
    pub progress: u64,
    pub recent_dirty: bool,
}
impl Default for Tasks {
    fn default() -> Self {
        Self {
            worker: None,
            worker_name: None,
            stop: Arc::default(),
            source: None,
            target: None,
            warning: None,
            ready: None,
            sending: None,
            selected: Default::default(),
            sending_draft: false,
            send_after_connect: None,
            outgoing: Default::default(),
            active: None,
            lease_started: Instant::now(),
            share_check: Instant::now(),
            progress: 0,
            recent_dirty: false,
        }
    }
}
impl Tasks {
    pub fn reserved(&self) -> bool {
        self.target.is_some()
            || self.worker.is_some()
            || self.warning.is_some()
            || self.ready.is_some()
    }
    pub fn choosing_recipient(&self) -> bool {
        self.source.is_some() && !self.reserved()
    }
    pub fn detach(&mut self) {
        // Approved work owns its own snapshot and recipient.
        self.target = None;
        self.source = None;
        self.send_after_connect = None;
    }
    pub fn clear_export(&mut self) {
        self.target = None;
        self.warning = None;
        self.ready = None;
        self.cancel_worker();
    }
    pub fn cancel_worker(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
pub(super) fn show_window() {
    // KPM coalesces this with an already running UI. Never grant consent here.
    tokio::task::spawn_blocking(|| {
        let _ = std::process::Command::new("/var/local/kmc/bin/kpm")
            .args(["launch", "mercury"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}
impl App {
    pub(super) fn identity(&self) -> io::Result<(String, String)> {
        let peer = self
            .live
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected)?
            .live
            .info()
            .peer_id;
        Ok((aliases::format(peer), self.aliases.name(peer)))
    }
    pub(super) fn record(&mut self, result: &str) {
        if let Some(t) = self.tasks.active.take() {
            self.tasks.sending = None;
            self.tasks.recent_dirty = true;
            if store::append(t, result).is_err() {
                eprintln!("Mercury history write failed")
            }
        }
        self.tasks.progress = 0;
    }
    pub(super) fn can_edit(&self) -> io::Result<()> {
        if self.tasks.sending_draft
            || self.tasks.send_after_connect.is_some()
            || self.tasks.reserved()
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(())
    }

    pub(super) async fn outbox(&self, page: usize) -> io::Result<()> {
        use crate::documents::PAGE_ROWS;
        let draft = &self.tasks.selected;
        let count = draft.items.len();
        let page = page.min(count.saturating_sub(1) / PAGE_ROWS);
        let start = page * PAGE_ROWS;
        self.event("files",json!({"outbox":true,"page":page,"pages":count.div_ceil(PAGE_ROWS).max(1),"more":count>start+PAGE_ROWS,"count":count,"revision":draft.revision})).await?;
        for (row, item) in draft.items.iter().enumerate().skip(start).take(PAGE_ROWS) {
            let mut label = item.folder.clone();
            label.push(item.name.clone());
            self.event("file_row",json!({"name":label.join("/"),"row":row,"missing":item.open(&self.documents).is_err()})).await?;
        }
        Ok(())
    }

    pub(super) async fn send_selected(&mut self) -> io::Result<()> {
        if self.tasks.active.is_some()
            || self.tasks.reserved()
            || self.tasks.selected.items.is_empty()
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let (_, peer) = self.identity()?;
        let mut list = std::collections::VecDeque::new();
        let mut files = Vec::new();
        for item in &self.tasks.selected.items {
            let name = &item.name;
            let Ok(file) = item.open(&self.documents) else {
                return self
                    .event("error", json!({"message":format!("请重新选择 {}",name)}))
                    .await;
            };
            list.push_back(store::Transfer {
                name: name.clone(),
                size: file.metadata()?.len(),
                peer: peer.clone(),
                received: false,
            });
            files.push((name.clone(), file));
        }
        self.file_command(Command::BatchHandles(files))?;
        self.tasks.sending_draft = true;
        self.tasks.active = list.pop_front();
        self.tasks.outgoing = list;
        self.event("sending", json!({"count":self.tasks.selected.items.len()}))
            .await
    }

    pub(super) fn send_file(&mut self, name: String, file: File) -> io::Result<()> {
        if self.tasks.active.is_some() || self.tasks.reserved() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let (_, peer) = self.identity()?;
        let pending = store::Transfer {
            size: file.metadata()?.len(),
            name: name.clone(),
            peer,
            received: false,
        };
        self.file_command(Command::Handle(name, file))?;
        self.tasks.active = Some(pending);
        Ok(())
    }
    pub(super) async fn show_inbox(&mut self, page: usize) -> io::Result<()> {
        let (page, pages, entries) =
            self.inbox
                .list(Path::new(super::INBOX), page, store::HISTORY_ROWS)?;
        self.event(
            "history",
            json!({"inbox":true, "page":page,"pages":pages,"more":page+1<pages}),
        )
        .await?;
        for item in entries {
            self.event(
                "history_row",
                json!({
                    "receipt":item.id,"name":item.name,"size":item.size,"time":item.time,
                    "received":true,"result":"saved"
                }),
            )
            .await?;
        }
        Ok(())
    }

    pub(super) async fn history(&self, page: usize) -> io::Result<()> {
        let (pages, rows) = store::page(page)?;
        let (page, rows) = if page >= pages {
            (pages - 1, store::page(pages - 1)?.1)
        } else {
            (page, rows)
        };
        self.event(
            "history",
            json!({"page":page,"pages":pages,"more":page + 1 < pages}),
        )
        .await?;
        for row in rows.into_iter().take(store::HISTORY_ROWS) {
            self.event("history_row", row).await?;
        }
        Ok(())
    }
    // A short, read-only summary. Never navigate the UI or change history
    // pagination when a new result arrives. Do no SQLite work while detached.
    pub(super) async fn recent(&mut self) -> io::Result<()> {
        self.tasks.recent_dirty = false;
        let (total, free) = rustix::fs::statvfs(super::DOCUMENTS)
            .map(|s| {
                (
                    s.f_blocks.saturating_mul(s.f_frsize),
                    s.f_bavail.saturating_mul(s.f_frsize),
                )
            })
            .unwrap_or_default();
        let rows = store::page(0).map(|(_, rows)| rows);
        self.event(
            "recent",
            json!({"total":total, "free":free, "available":rows.is_ok()}),
        )
        .await?;
        for row in rows.unwrap_or_default().into_iter().take(6) {
            self.event("recent_row", row).await?;
        }
        Ok(())
    }
    pub(super) async fn snapshot(&mut self) -> io::Result<()> {
        self.event("hello", json!({"version":env!("CARGO_PKG_VERSION"),"name":self.local_name,"count":self.tasks.selected.items.len(),"revision":self.tasks.selected.revision})).await?;
        self.tasks.recent_dirty = true;
        if let Some(link) = &self.live {
            let (peer, name) = self.identity()?;
            self.event(
                "session",
                json!({"peer":peer,"name":name,"network":link.network.name()}),
            )
            .await?;
        } else if self.connecting.is_none() && !self.tasks.reserved() {
            self.event("idle", json!({})).await?;
        }
        if let Some(t) = &self.tasks.active {
            if let Some(id) = &self.pending_offer {
                self.event(
                    "file_offer",
                    json!({"transfer":id,"name":t.name,"size":t.size}),
                )
                .await?;
            } else {
                self.event(
                    "file_progress",
                    json!({"name":t.name,"size":t.size,"bytes":self.tasks.progress}),
                )
                .await?;
            }
        } else if let Some(ready) = &self.tasks.ready {
            self.event(
                "exporting",
                json!({"name":ready.product.source.name, "connecting":true}),
            )
            .await?;
        } else if self.tasks.worker.is_some() {
            self.event("exporting", json!({"name":self.tasks.worker_name}))
                .await?;
        } else if let Some(p) = &self.tasks.warning {
            self.warning(p).await?;
        } else {
            self.handoff().await?;
        }
        Ok(())
    }
    pub(super) async fn stop_export(&mut self) -> io::Result<()> {
        if self.tasks.ready.is_some()
            && let Some(connector) = &self.connecting
        {
            connector.cancel();
        }
        let pending = self.tasks.reserved() || self.tasks.source.is_some();
        self.tasks.clear_export();
        self.tasks.source = None;
        // Once queued, the PDF belongs to the file service.
        if pending && self.tasks.worker.is_none() {
            self.export_error("导出已关闭").await?;
        }
        Ok(())
    }
    pub(super) async fn handoff(&mut self) -> io::Result<()> {
        if !self.services.export {
            return Ok(());
        }
        if self.tasks.reserved() || self.tasks.active.is_some() || self.connecting.is_some() {
            return Ok(());
        }
        if Path::new(HOME).join("share.json").exists() {
            self.tasks.source = None;
            match tokio::task::spawn_blocking(export::take)
                .await
                .unwrap_or(Err("读取失败"))
            {
                Ok(source) => self.tasks.source = source,
                Err(reason) => {
                    return self
                        .event("export_error", json!({"message":reason,"reset":true}))
                        .await;
                }
            }
        }
        if let Some(doc) = &self.tasks.source {
            self.event(
                "export",
                json!({"name":doc.name,"pages":doc.pages,"mode":doc.mode}),
            )
            .await?;
            if let Some(link) = &self.live {
                let id = link.live.info().peer_id;
                self.export_target(id, self.aliases.name(id)).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn export_target(
        &mut self,
        peer: peer_runtime::PeerId,
        name: String,
    ) -> io::Result<()> {
        if !self.tasks.choosing_recipient()
            || !self.runtime.is_pinned(peer)
            || self.tasks.active.is_some()
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        // This also covers a just-completed first pairing and a share opened
        // on an existing idle connection. Do not hold either for the converter.
        if self.live.is_some() {
            self.close_radio().await?;
            self.next_retry = Instant::now();
        }
        self.tasks.target = Some(peer);
        self.event(
            "export_target",
            json!({"peer":aliases::format(peer), "name":name}),
        )
        .await
    }

    pub(super) async fn convert(&mut self, mode: Option<String>) -> io::Result<()> {
        if !self.services.export {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if self.tasks.active.is_some()
            || self.live.is_some()
            || self.connecting.is_some()
            || self.tasks.worker.is_some()
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let peer = self
            .tasks
            .target
            .filter(|id| self.runtime.is_pinned(*id))
            .ok_or(io::ErrorKind::NotFound)?;
        let src = self
            .tasks
            .source
            .as_ref()
            .ok_or(io::ErrorKind::NotFound)?
            .clone();
        self.transfer = Some(self.power.acquire_transfer(TRANSFER_BUDGET)?);
        self.tasks.target = None;
        self.tasks.lease_started = Instant::now();
        let stop = Arc::new(AtomicBool::new(false));
        self.tasks.stop = stop.clone();
        self.tasks.worker_name = Some(src.name.clone());
        self.tasks.worker = Some(tokio::task::spawn_blocking(move || {
            src.convert(peer, stop, mode)
        }));
        self.event("exporting", json!({"name":self.tasks.worker_name}))
            .await
    }
    async fn warning(&self, p: &export::Product) -> io::Result<()> {
        self.event(
            "export_warning",
            json!({"name":p.source.name,"pages":p.damaged,"unlocated":p.unlocated}),
        )
        .await
    }
    pub(super) async fn finish_export(
        &mut self,
        result: Result<export::Product, &'static str>,
    ) -> io::Result<()> {
        self.tasks.worker = None;
        self.tasks.worker_name = None;
        self.transfer = None;
        let result = if !self.services.export || self.tasks.stop.load(Ordering::Relaxed) {
            Err("已取消导出")
        } else {
            result
        };
        match result {
            Ok(p) => {
                if !p.damaged.is_empty() || p.unlocated != 0 {
                    self.warning(&p).await?;
                    self.tasks.warning = Some(p);
                } else {
                    self.queue_export(p).await?;
                }
            }
            Err(message) => {
                self.event(
                    "export_error",
                    json!({"message":message,"reset":self.tasks.source.is_none()}),
                )
                .await?
            }
        }
        Ok(())
    }
    pub(super) async fn confirm(&mut self, allow: bool) -> io::Result<()> {
        if allow && !self.services.export {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let product = self.tasks.warning.take().ok_or(io::ErrorKind::NotFound)?;
        if !allow {
            return self.export_error("已取消发送").await;
        }
        self.queue_export(product).await
    }

    async fn queue_export(&mut self, product: export::Product) -> io::Result<()> {
        // Re-check the annotation index after a potentially long user decision.
        // No session (or peer idle timer) exists during this check.
        if !product.source.current() {
            return self.export_error("笔记已更改，请重新分享").await;
        }
        self.tasks.source = None;
        self.event(
            "exporting",
            json!({"name":product.source.name,"connecting":true}),
        )
        .await?;
        self.tasks.ready = Some(Ready {
            product,
            since: Instant::now(),
        });
        self.connect_export().await
    }

    pub(super) async fn connect_export(&mut self) -> io::Result<()> {
        let Some(ready) = &self.tasks.ready else {
            return Ok(());
        };
        if self.connecting.is_some() {
            return Ok(());
        }
        let target = ready.product.recipient;
        if !self.runtime.is_pinned(target) {
            return self.export_error("配对已失效，请重新配对").await;
        }
        if ready.since.elapsed() >= Duration::from_secs(30) || self.scan_cleanup_failed {
            return self
                .export_error("PDF 已生成，未找到接收设备，请重新分享")
                .await;
        }
        let row = self.scan.as_ref().and_then(|scan| {
            scan.rows.iter().find(|d| {
                matches!(d.authentication(), super::D1Authentication::Resume(peer) if peer == target)
            })
        });
        if let Some(row) = row
            && self.select(row.id().1).is_err()
        {
            return self.export_error("无法连接接收设备，请重新分享").await;
        }
        Ok(())
    }

    pub(super) async fn export_error(&mut self, message: &str) -> io::Result<()> {
        self.tasks.ready = None;
        self.tasks.source = None;
        self.event("export_error", json!({"message":message,"reset":true}))
            .await
    }

    pub(super) async fn send_export(&mut self) -> io::Result<()> {
        let peer = self
            .live
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected)?
            .live
            .info()
            .peer_id;
        let ready = self.tasks.ready.take().ok_or(io::ErrorKind::NotFound)?;
        let product = ready.product;
        if !self.services.export || !self.runtime.is_pinned(peer) || !product.authorized(peer) {
            return self.export_error("文档或设备已变化，请重新分享").await;
        }
        let pending = store::Transfer {
            name: product.source.name,
            size: product.pdf.size(),
            peer: self.aliases.name(peer),
            received: false,
        };
        if self
            .file_command(Command::PreparedKindle(product.pdf))
            .is_err()
        {
            return self.export_error("无法发送 PDF，请重新分享").await;
        }
        self.tasks.sending = Some(product.dir);
        self.event("export_queued", json!({"name":pending.name}))
            .await?;
        self.tasks.active = Some(pending);
        Ok(())
    }
}
