use super::{App, HOME, TRANSFER_BUDGET, aliases, export, store};
use mercury_core::Command;
use peer_platform_kindle::KindleTransferGuard;
use serde_json::json;
use std::{
    fs::File,
    io,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::JoinHandle};

const EXPORT_CONNECT_BUDGET: Duration = Duration::from_secs(30);

#[cfg(test)]
#[path = "slow_export.rs"]
mod slow_export;

// Discovery rows expire and can be merged while the converter runs. Only
// resume the identity selected by the user, never a name or a saved row.
pub(super) struct Ready {
    product: export::Product,
    since: Instant,
}

struct DeferredSend {
    active: store::Transfer,
    operation: Option<u64>,
    outgoing: std::collections::VecDeque<store::Transfer>,
    draft: bool,
    pdf: Option<tempfile::TempDir>,
}

pub(super) struct Tasks {
    pub preview_worker: Option<JoinHandle<Option<tempfile::TempDir>>>,
    preview_dir: Option<tempfile::TempDir>,
    preview_serial: u64,
    pub worker: Option<JoinHandle<Result<export::Product, &'static str>>>,
    worker_name: Option<String>,
    stop: watch::Sender<bool>,
    source: Option<export::Source>,
    target: Option<peer_runtime::PeerId>,
    warning: Option<export::Product>,
    pub ready: Option<Ready>,
    pub export_operation: Option<u64>,
    sending: Option<tempfile::TempDir>,
    pub selected: crate::documents::Draft,
    pub send_after_connect: Option<(peer_runtime::PeerId, u64)>,
    pub sending_draft: bool,
    pub outgoing: std::collections::VecDeque<store::Transfer>,
    pub active: Option<store::Transfer>,
    pub file_operation: Option<u64>,
    deferred_send: Option<DeferredSend>,
    lease: Option<(KindleTransferGuard, Instant)>,
    pub share_check: Instant,
    pub progress: u64,
    pub recent_dirty: bool,
}
impl Default for Tasks {
    fn default() -> Self {
        Self {
            preview_worker: None,
            preview_dir: None,
            preview_serial: 0,
            worker: None,
            worker_name: None,
            stop: watch::channel(false).0,
            source: None,
            target: None,
            warning: None,
            ready: None,
            export_operation: None,
            sending: None,
            selected: Default::default(),
            sending_draft: false,
            send_after_connect: None,
            outgoing: Default::default(),
            active: None,
            file_operation: None,
            deferred_send: None,
            lease: None,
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
        self.stop_preview();
        // Approved work owns its own snapshot and recipient.
        self.target = None;
        self.source = None;
        self.send_after_connect = None;
    }
    pub fn clear_export(&mut self) {
        self.stop_preview();
        self.target = None;
        self.warning = None;
        self.ready = None;
        self.export_operation = None;
        self.cancel_worker();
    }
    pub fn cancel_worker(&self) {
        self.stop.send_replace(true);
    }

    fn stop_preview(&mut self) {
        if let Some(worker) = self.preview_worker.take() {
            // Dropping run_tool's child stops the converter as well.
            worker.abort();
        }
        self.preview_dir = None;
    }

    pub fn release_export_lease(&mut self) {
        self.lease = None;
    }

    pub fn has_export_lease(&self) -> bool {
        self.lease.is_some()
    }

    pub fn defer_send(&mut self) {
        self.deferred_send = Some(DeferredSend {
            active: self.active.take().expect("queued transfer metadata"),
            operation: self.file_operation.take(),
            outgoing: std::mem::take(&mut self.outgoing),
            draft: std::mem::take(&mut self.sending_draft),
            pdf: self.sending.take(),
        });
    }

    pub fn restore_send(&mut self) -> bool {
        let Some(send) = self.deferred_send.take() else {
            return false;
        };
        self.active = Some(send.active);
        self.file_operation = send.operation;
        self.outgoing = send.outgoing;
        self.sending_draft = send.draft;
        self.sending = send.pdf;
        true
    }
}
pub(super) fn show_window() {
    // KPM coalesces this with an already running UI. Never grant consent here.
    tokio::task::spawn_blocking(|| {
        let _ = std::process::Command::new("/var/local/kmc/bin/kpm")
            .args(["launch", super::PACKAGE])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}
impl App {
    pub(super) fn identity(&self) -> io::Result<(String, String)> {
        let peer = self
            .radio
            .connected()
            .ok_or(io::ErrorKind::NotConnected)?
            .link
            .live
            .info()
            .peer_id;
        Ok((aliases::format(peer), self.aliases.name(peer)))
    }
    pub(super) fn record_draft_sent(&mut self) -> io::Result<()> {
        let transfer = self.tasks.active.take().ok_or(io::ErrorKind::InvalidData)?;
        self.tasks.sending = None;
        self.tasks.progress = 0;
        self.tasks.recent_dirty = true;
        store::sent(store::db(), &mut self.tasks.selected, &transfer)
    }

    pub(super) fn record(&mut self, result: &str) {
        if let Some(t) = self.tasks.active.take() {
            self.tasks.sending = None;
            self.write_history(t, result);
        }
        self.tasks.progress = 0;
    }

    pub(super) fn record_deferred_send(&mut self, result: &str) {
        if let Some(send) = self.tasks.deferred_send.take() {
            self.write_history(send.active, result);
        }
    }

    fn write_history(&mut self, transfer: store::Transfer, result: &str) {
        self.tasks.recent_dirty = true;
        if store::append(transfer, result).is_err() {
            eprintln!("Mercury history write failed")
        }
    }

    pub(super) fn can_edit(&self) -> io::Result<()> {
        if self.tasks.sending_draft
            || self
                .tasks
                .deferred_send
                .as_ref()
                .is_some_and(|send| send.draft)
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
        if self.file_busy() || self.tasks.reserved() || self.tasks.selected.items.is_empty() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let (_, peer) = self.identity()?;
        let mut list = std::collections::VecDeque::new();
        let mut files = Vec::new();
        for item in &self.tasks.selected.items {
            let name = &item.name;
            let Ok(file) = item.open(&self.documents) else {
                return self
                    .event("error", json!({"message":"select_again", "name": name}))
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
        self.event(
            "sending",
            json!({"count":self.tasks.selected.items.len(),"operation":self.tasks.file_operation}),
        )
        .await
    }

    pub(super) fn send_file(&mut self, name: String, file: File) -> io::Result<()> {
        if self.file_busy() || self.tasks.reserved() {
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
    pub(super) async fn publish_waiting(&self) -> io::Result<()> {
        let name = self.tasks.active.as_ref().map(|t| &t.name);
        self.event(
            "waiting",
            json!({"name":name,"batch":self.batch_count(),"operation":self.tasks.file_operation}),
        )
        .await
    }

    pub(super) async fn snapshot(&mut self) -> io::Result<()> {
        self.event("hello", json!({"version":super::VERSION,"language":self.language,"locale":self.locale,"name":self.local_name,"count":self.tasks.selected.items.len(),"revision":self.tasks.selected.revision})).await?;
        self.tasks.recent_dirty = true;
        if let Some(connected) = self.radio.connected() {
            let (peer, name) = self.identity()?;
            self.event(
                "session",
                json!({"peer":peer,"name":name,"network":connected.link.network.name()}),
            )
            .await?;
        } else if self.radio.handing_off() {
            self.publish_handoff().await?;
        } else if self.radio.blocked() || !self.tasks.reserved() {
            self.publish_unlinked_radio().await?;
        }
        if let Some(connected) = self.radio.connected().filter(|c| c.file.busy()) {
            let file = &connected.file;
            if let Some((id, t)) = file.offer_id().zip(self.tasks.active.as_ref()) {
                self.event(
                    "file_offer",
                    json!({"transfer":id,"name":t.name,"batch":self.batch_count(),"size":t.size,"operation":self.tasks.file_operation}),
                )
                .await?;
            } else if let Some(stage) = self.file_stage() {
                self.event("file_stage", stage).await?;
            } else if file.awaiting_batch_file() {
                self.event(
                    "file_batch_waiting",
                    json!({"operation":self.tasks.file_operation}),
                )
                .await?;
            } else if file.waiting_for_approval() {
                self.publish_waiting().await?;
            } else if file.has_lease() {
                self.publish_file_preparing().await?;
            } else if file.rejecting() {
                self.event(
                    "file_rejecting",
                    json!({"operation":self.tasks.file_operation}),
                )
                .await?;
            }
        } else if let Some(ready) = &self.tasks.ready {
            self.event(
                "exporting",
                json!({"name":ready.product.source.name, "connecting":true,"operation":self.tasks.export_operation}),
            )
            .await?;
        } else if self.tasks.worker.is_some() {
            self.event(
                "exporting",
                json!({"name":self.tasks.worker_name,"operation":self.tasks.export_operation}),
            )
            .await?;
        } else if let Some(p) = &self.tasks.warning {
            self.warning(p).await?;
        } else {
            self.handoff().await?;
        }
        Ok(())
    }
    pub(super) async fn stop_export(&mut self) -> io::Result<()> {
        if self.tasks.ready.is_some() && self.radio.handing_off() {
            self.radio.cancel_handoff();
            self.publish_handoff().await?;
        }
        let pending = self.tasks.reserved() || self.tasks.source.is_some();
        self.tasks.clear_export();
        self.tasks.source = None;
        // Once queued, the PDF belongs to the file service.
        if pending && self.tasks.worker.is_none() {
            self.export_error("export_off").await?;
        }
        Ok(())
    }
    pub(super) async fn handoff(&mut self) -> io::Result<()> {
        if !self.services.export {
            return Ok(());
        }
        if self.tasks.reserved() || self.file_busy() || self.radio.handing_off() {
            return Ok(());
        }
        if Path::new(HOME).join("share.json").exists() {
            self.tasks.source = None;
            match tokio::task::spawn_blocking(export::take)
                .await
                .unwrap_or(Err("read_failed"))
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
            if let Some(connected) = self.radio.connected() {
                let id = connected.link.live.info().peer_id;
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
            || self.forget_queue.pending(peer)
            || self.file_busy()
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        // This also covers a just-completed first pairing and a share opened
        // on an existing idle connection. Do not hold either for the converter.
        if self.radio.connected().is_some() {
            let closed = self.close_radio().await;
            self.next_retry = Instant::now();
            self.publish_unlinked_radio().await?;
            if let Err(error) = closed {
                self.error(&error).await?;
                if self.radio.blocked() {
                    return self.export_error("release_failed").await;
                }
            }
        }
        self.tasks.target = Some(peer);
        self.event(
            "export_target",
            json!({"peer":aliases::format(peer), "name":name}),
        )
        .await
    }

    pub(super) fn preview_pages(&mut self, first: u32, serial: u64) -> io::Result<()> {
        self.tasks.stop_preview();
        if first == 0 {
            return Ok(());
        }
        let source = self
            .tasks
            .source
            .as_ref()
            .filter(|s| {
                self.services.export
                    && self.tasks.target.is_some()
                    && self.tasks.worker.is_none()
                    && s.mode != "book"
                    && first <= s.pages
            })
            .ok_or(io::ErrorKind::InvalidInput)?
            .clone();
        self.tasks.preview_serial = serial;
        self.tasks.preview_worker = Some(tokio::spawn(
            async move { source.preview(first).await.ok() },
        ));
        Ok(())
    }

    pub(super) async fn finish_preview(
        &mut self,
        dir: Option<tempfile::TempDir>,
    ) -> io::Result<()> {
        self.tasks.preview_worker = None;
        self.tasks.preview_dir = dir;
        let token = self
            .tasks
            .preview_dir
            .as_ref()
            .and_then(|d| d.path().file_name()?.to_str()?.strip_prefix("preview-"))
            .unwrap_or_default();
        self.event(
            "page_preview",
            json!({"serial": self.tasks.preview_serial, "token": token}),
        )
        .await
    }

    pub(super) async fn convert(
        &mut self,
        mode: Option<String>,
        pages: Option<String>,
    ) -> io::Result<()> {
        if !self.services.export {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if self.file_busy()
            || self.radio.connected().is_some()
            || self.radio.handing_off()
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
        let operation = self.new_operation()?;
        self.tasks.stop_preview();
        self.tasks.lease = Some((
            self.power.acquire_transfer(TRANSFER_BUDGET)?,
            Instant::now(),
        ));
        self.tasks.export_operation = Some(operation);
        let (cancel, stop) = watch::channel(false);
        self.tasks.stop = cancel;
        self.tasks.worker_name = Some(src.name.clone());
        let locale = self.locale;
        self.tasks.worker = Some(tokio::task::spawn_blocking(move || {
            src.convert(peer, stop, mode, pages, locale)
        }));
        self.event(
            "exporting",
            json!({"name":self.tasks.worker_name,"operation":operation}),
        )
        .await
    }

    pub(super) fn renew_export_lease(&mut self) {
        if self
            .tasks
            .lease
            .as_ref()
            .is_some_and(|(_, started)| started.elapsed() >= Duration::from_secs(10 * 60))
            && let Ok(lease) = self.power.acquire_transfer(TRANSFER_BUDGET)
        {
            self.tasks.lease = Some((lease, Instant::now()));
        }
    }
    async fn warning(&self, p: &export::Product) -> io::Result<()> {
        self.event(
            "export_warning",
            json!({"name":p.source.name,"pages":p.damaged,"unlocated":p.unlocated,"operation":self.tasks.export_operation}),
        )
        .await
    }
    pub(super) async fn finish_export(
        &mut self,
        result: Result<export::Product, &'static str>,
    ) -> io::Result<()> {
        self.tasks.worker = None;
        self.tasks.worker_name = None;
        self.tasks.release_export_lease();
        let recipient = self.tasks.target.take();
        if !self.services.export || *self.tasks.stop.borrow() {
            return self.export_error("export_cancelled").await;
        }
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
                self.tasks.export_operation = None;
                self.tasks.target = recipient.filter(|peer| self.runtime.is_pinned(*peer));
                let reset = self.tasks.source.is_none() || self.tasks.target.is_none();
                if reset {
                    self.tasks.source = None;
                }
                self.event("export_error", json!({"message":message,"reset":reset}))
                    .await?
            }
        }
        Ok(())
    }
    pub(super) async fn confirm(&mut self, operation: u64, allow: bool) -> io::Result<()> {
        if self.tasks.export_operation != Some(operation) {
            return Ok(());
        }
        if allow && !self.services.export {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let product = self.tasks.warning.take().ok_or(io::ErrorKind::NotFound)?;
        if !allow {
            return self.export_error("send_cancelled").await;
        }
        self.queue_export(product).await
    }

    async fn queue_export(&mut self, product: export::Product) -> io::Result<()> {
        // Re-check the annotation index after a potentially long user decision.
        // No session (or peer idle timer) exists during this check.
        if !product.source.current() {
            return self.export_error("changed_note").await;
        }
        self.tasks.source = None;
        self.event(
            "exporting",
            json!({"name":product.source.name,"connecting":true,"operation":self.tasks.export_operation}),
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
        if self.radio.handing_off() {
            return Ok(());
        }
        let target = ready.product.recipient;
        if !self.runtime.is_pinned(target) {
            return self.export_error("paired_expired").await;
        }
        if ready.since.elapsed() >= EXPORT_CONNECT_BUDGET || self.radio.blocked() {
            return self.export_error("pdf_target").await;
        }
        let row = self.radio.scan().and_then(|scan| {
            scan.rows.iter().find(|d| {
                matches!(d.authentication(), super::D1Authentication::Resume(peer) if peer == target)
            })
        });
        if let Some(row) = row {
            if self.select(row.id().1).is_err() {
                return self.export_error("target_connection").await;
            }
            self.publish_handoff().await?;
        }
        Ok(())
    }

    pub(super) fn export_deadline(&self) -> Option<Instant> {
        if self.radio.handing_off() {
            return None;
        }
        self.tasks
            .ready
            .as_ref()
            .map(|ready| ready.since + EXPORT_CONNECT_BUDGET)
    }

    pub(super) async fn export_error(&mut self, message: &str) -> io::Result<()> {
        self.tasks.ready = None;
        self.tasks.warning = None;
        self.tasks.export_operation = None;
        self.tasks.source = None;
        self.event("export_error", json!({"message":message,"reset":true}))
            .await
    }

    pub(super) async fn send_export(&mut self) -> io::Result<()> {
        let peer = self
            .radio
            .connected()
            .ok_or(io::ErrorKind::NotConnected)?
            .link
            .live
            .info()
            .peer_id;
        let ready = self.tasks.ready.take().ok_or(io::ErrorKind::NotFound)?;
        let product = ready.product;
        if !self.services.export || !self.runtime.is_pinned(peer) || !product.authorized(peer) {
            return self.export_error("changed_source").await;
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
            return self.export_error("pdf_send").await;
        }
        self.tasks.sending = Some(product.dir);
        self.tasks.export_operation = None;
        self.event(
            "export_queued",
            json!({"name":pending.name,"operation":self.tasks.file_operation}),
        )
        .await?;
        self.tasks.active = Some(pending);
        Ok(())
    }
}
