mod aliases;
mod annotations;
mod ble_round;
mod connection;
mod discovery;
mod export;
mod file_flow;
mod overlay;
mod radio;
mod services;
mod store;
mod tasks;
mod updates;
mod wlan;

use std::{
    future::pending,
    io,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use mercury_core::{Command, Update};
use peer_platform::D1Authentication;
use peer_platform_kindle::{KindleBleDriver, KindlePowerManager};
use peer_runtime::{Carrier, Device, DiscoveryEvent, Error, PeerRuntime};
use serde_json::{Value, json};
use tokio::{
    runtime::Runtime,
    signal::unix::{SignalKind, signal},
};

use crate::{
    documents::Browser,
    ipc::{Network, Op, Request, Server},
};
use aliases::Aliases;
use connection::{ConnectEvent, Connecting, Context, HandoffError, runtime_error};
use discovery::Scan;
use file_flow::IncomingOffer;
use radio::{Handoff, HandoffStage, Prompt, Radio, Resource};

// Set by the distribution build only. A developer binary remains isolated
// regardless of the environment it inherits from a reader's launcher.
const DISTRIBUTION: bool =
    matches!(option_env!("MERCURY_DISTRIBUTION"), Some(s) if matches!(s.as_bytes(), b"1"));
const PACKAGE: &str = if DISTRIBUTION {
    "mercury"
} else {
    "mercury-dev"
};
const VERSION: &str = if DISTRIBUTION {
    env!("CARGO_PKG_VERSION")
} else {
    "0.0.1-dev"
};
const DOCUMENTS: &str = "/mnt/us/documents";
const INBOX: &str = if DISTRIBUTION {
    "/mnt/us/documents/Mercury"
} else {
    "/mnt/us/documents/Mercury Dev"
};
#[cfg(test)]
const HOME: &str = ".";
#[cfg(not(test))]
const HOME: &str = if DISTRIBUTION {
    "/pdata/mercury"
} else {
    "/pdata/mercury-dev"
};
const HELPER: &str = if DISTRIBUTION {
    "/pdata/.mercury/mercury-ble"
} else {
    "/pdata/.mercury-dev/mercury-ble"
};
// The Kindle SDK has no power snapshot notification, and its LAN lease
// only discovers interface loss when refreshed against the OS.
const HARDWARE_CHECK: Duration = Duration::from_millis(250);
const SHARE_CHECK: Duration = Duration::from_secs(2);
const SCAN_RETRY: Duration = Duration::from_secs(6);
const TRANSFER_BUDGET: Duration = Duration::from_secs(16 * 60);

pub fn run() -> io::Result<()> {
    let executor = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .enable_all()
            .build()?,
    );
    executor.block_on(async {
        if std::env::args_os().skip(1).collect::<Vec<_>>() != ["--service"] {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        unsafe {
            libc::umask(0o077);
        }
        let home = Path::new(HOME);
        let ipc = Server::start(home)?;
        store::init()?;
        let mut app = App::open(ipc, executor.clone(), 0)?;
        let pid_path = home.join("service.pid");
        {
            use std::io::Write;
            let mut pid = tempfile::NamedTempFile::new_in(home)?;
            writeln!(pid, "{}", std::process::id())?;
            pid.persist(&pid_path).map_err(|e| e.error)?;
        }
        let loop_result = app.drive(true).await;
        app.overlay.stop().await;
        let _ = std::fs::remove_file(pid_path);
        let _ = std::fs::remove_file(home.join("mercury.sock"));
        app.tasks.cancel_worker();
        let cleanup = app.cleanup().await;
        if cleanup.is_err() {
            let _ = app.event("error", json!({"message":"check_network"})).await;
        }
        let _ = app.event("closed", json!({})).await;
        if let Some(release) = app.updates.pending.take() {
            let result = match cleanup {
                Ok(()) => updates::install(&release).await,
                Err(error) => Err(error),
            };
            drop(app);
            updates::relaunch()?;
            return result;
        }
        loop_result
            .or_else(|error| {
                if matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
                ) {
                    Ok(())
                } else {
                    Err(error)
                }
            })
            .and(cleanup)
    })
}

struct App {
    ipc: Server,
    executor: Arc<Runtime>,
    runtime: PeerRuntime,
    forget_queue: mercury_core::ForgetQueue,
    ble: Arc<KindleBleDriver>,
    power: Arc<KindlePowerManager>,
    documents: Browser,
    inbox: crate::documents::Inbox,
    local_name: String,
    aliases: Aliases,
    generation: u64,
    operation_serial: u64,
    last_request: u64,
    radio: Radio,
    next_retry: Instant,
    tasks: tasks::Tasks,
    overlay: overlay::Overlay,
    services: services::Services,
    language: crate::preferences::Language,
    locale: &'static str,
    updates: updates::Updates,
    last_services: Option<services::Status>,
    automatic: std::collections::BTreeSet<String>,
}

enum Input {
    Request(io::Result<Request>),
    Radio(radio::Input),
    Export(Result<export::Product, &'static str>),
    Preview(Option<tempfile::TempDir>),
    ExportExpired,
    RetryScan,
    WlanChanged(io::Result<()>),
    CheckShare,
    UpgradeSignal,
    UpgradeCheck(Result<updates::Checked, &'static str>),
    CheckHardware,
    Overlay(bool),
    Signal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CancelTarget {
    File,
    Handoff,
    Export,
}

fn cancel_target(
    operation: u64,
    file: Option<u64>,
    handoff: Option<u64>,
    export: Option<u64>,
) -> Option<CancelTarget> {
    [
        (file, CancelTarget::File),
        (handoff, CancelTarget::Handoff),
        (export, CancelTarget::Export),
    ]
    .into_iter()
    .find_map(|(active, target)| (active == Some(operation)).then_some(target))
}

impl App {
    fn open(ipc: Server, executor: Arc<Runtime>, last_request: u64) -> io::Result<Self> {
        let aliases = Aliases::load(store::db())?;
        let runtime =
            PeerRuntime::open_compact(Path::new(HOME).join("runtime")).map_err(runtime_error)?;
        let mut tasks = tasks::Tasks::default();
        tasks.selected = crate::documents::Draft::load(store::db())?;
        let language = store::language()?;
        Ok(Self {
            language,
            locale: language.current(),
            updates: Default::default(),
            ipc,
            executor,
            runtime,
            forget_queue: mercury_core::ForgetQueue::with_store(Arc::new(store::db().clone()))?,
            local_name: aliases::local_name(store::db())?,
            aliases,
            ble: Arc::new(KindleBleDriver::new(HELPER.into())?),
            power: Arc::new(KindlePowerManager::start()?),
            documents: Browser::open(Path::new(DOCUMENTS))?,
            inbox: Default::default(),
            last_request,
            generation: 0,
            operation_serial: 0,
            radio: Radio::default(),
            next_retry: Instant::now(),
            tasks,
            overlay: overlay::Overlay::default(),
            automatic: store::automatic()?,
            services: store::services()?,
            last_services: None,
        })
    }

    async fn drive(&mut self, auto_discover: bool) -> io::Result<()> {
        self.finish_forgets().await?;
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut upgrade = signal(SignalKind::user_defined2())?;
        let mut hardware = tokio::time::interval(HARDWARE_CHECK);
        hardware.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Subscribe before the first scan, so an address acquired during
        // startup cannot be missed. Only rescan while discovery owns the radio.
        let mut wlan = wlan::Changes::open().ok();
        let mut fallback = tokio::time::interval(SCAN_RETRY);
        fallback.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            self.publish_services().await?;
            if self.ipc.ready && self.tasks.recent_dirty {
                self.recent().await?;
            }
            if self
                .radio
                .connected()
                .is_some_and(|connected| connected.release_when_idle && !connected.file.busy())
                && !self.radio.draining()
                && !self.ipc.ready
                && !self.tasks.reserved()
            {
                self.disconnect().await?;
            }
            let retry = auto_discover
                && self.radio.idle()
                && (self.ipc.ready
                    || (self.services.wifi || self.services.bluetooth)
                        && !self.runtime.paired_peers().is_empty());
            let check_hardware = self.tasks.has_export_lease()
                || !self.radio.draining()
                    && self
                        .radio
                        .connected()
                        .is_some_and(|c| c.file.has_lease() || c.link.lan.is_some());
            let export_deadline = self.export_deadline();
            let scanning = self.radio.scan().is_some();
            let share_deadline = self.tasks.share_check + SHARE_CHECK;
            let input = tokio::select! {
                _ = terminate.recv() => Input::Signal,
                _ = upgrade.recv() => Input::UpgradeSignal,
                checked = self.updates.next() => Input::UpgradeCheck(checked),
                _ = interrupt.recv() => Input::Signal,
                ready = self.overlay.next() => Input::Overlay(ready),
                request = self.ipc.recv() => Input::Request(request),
                finished=async {
                    if let Some(worker)=&mut self.tasks.worker { worker.await.unwrap_or(Err("export_interrupted")) }
                    else {pending().await}
                }=>Input::Export(finished),
                result = async {
                    match &mut self.tasks.preview_worker {
                        Some(worker) => worker.await.unwrap_or_default(),
                        None => pending().await,
                    }
                } => Input::Preview(result),
                event = self.radio.next() => Input::Radio(event),
                result = async {
                    match &wlan {
                        Some(events) => events.changed().await,
                        None => {
                            fallback.tick().await;
                            Ok(())
                        }
                    }
                }, if scanning || retry => Input::WlanChanged(result),
                _ = async {
                    if let Some(deadline) = export_deadline {
                        tokio::time::sleep_until(deadline.into()).await;
                    } else {
                        pending().await
                    }
                } => Input::ExportExpired,
                _ = tokio::time::sleep_until(self.next_retry.into()), if retry => Input::RetryScan,
                _ = tokio::time::sleep_until(share_deadline.into()), if self.ipc.ready && self.services.export => Input::CheckShare,
                _ = hardware.tick(), if check_hardware => Input::CheckHardware,
            };
            match input {
                Input::Signal => return Ok(()),
                Input::UpgradeSignal => {
                    if self.update_idle() {
                        return Ok(());
                    }
                }
                Input::UpgradeCheck(checked) => {
                    self.finish_update(checked).await?;
                    if self.updates.pending.is_some() {
                        return Ok(());
                    }
                }
                Input::Overlay(ready) => self.overlay_transition(ready).await?,
                Input::Request(result) => match result {
                    Ok(hello)
                        if !self.ipc.ready
                            && hello.generation == 0
                            && matches!(hello.op, Op::Hello {}) =>
                    {
                        self.inbox.reset();
                        self.last_request = hello.id;
                        self.ipc.ready = true;
                        let standby = self.close_scan().await;
                        self.next_retry = Instant::now();
                        if let Some(connected) = self.radio.connected_mut() {
                            connected.release_when_idle = false;
                        }
                        let locale = self.language.current();
                        if self.locale != locale {
                            self.overlay.stop().await;
                            self.locale = locale;
                        }
                        self.snapshot().await?;
                        self.report_install().await?;
                        if let Err(error) = standby {
                            self.error(&error).await?;
                        }
                        self.configure_overlay(None).await?;
                    }
                    Ok(req)
                        if self.ipc.ready
                            && req.id > self.last_request
                            && !matches!(req.op, Op::Hello {}) =>
                    {
                        if !self.request(req).await? {
                            return Ok(());
                        }
                    }
                    _ => {
                        let was_ready = self.ipc.ready;
                        self.ipc.detach();
                        if !was_ready {
                            continue;
                        }
                        self.tasks.detach();
                        self.updates.detach();
                        if let Some(connected) = self.radio.connected_mut() {
                            connected.release_when_idle =
                                !(self.services.wifi && self.services.bluetooth);
                        }
                        if self.tasks.ready.is_none() {
                            self.radio.cancel_handoff();
                        }
                        let _ = self.close_scan().await;
                        self.next_retry = Instant::now();
                    }
                },
                Input::Export(result) => self.finish_export(result).await?,
                Input::Preview(result) => self.finish_preview(result).await?,
                Input::Radio(radio::Input::Connecting(update)) => {
                    self.connection(update).await?;
                    // Closing during pairing cancels the connector. Re-arm trusted
                    // standby only after the SDK has released its discovery round.
                    if self.radio.idle() {
                        self.next_retry = Instant::now();
                    }
                }
                Input::Radio(radio::Input::Connected(update)) => self.update(update).await?,
                Input::Radio(radio::Input::Discovery(event)) => {
                    self.discovery(event).await?;
                    self.connect_export().await?;
                }
                Input::Radio(radio::Input::PresenceChanged) => {}
                Input::Radio(radio::Input::LanLost) => self.link_lost().await?,
                Input::ExportExpired => self.connect_export().await?,
                Input::RetryScan => {
                    let _ = self.start_scan().await;
                }
                Input::WlanChanged(result) => {
                    if result.is_err() {
                        wlan = None;
                    }
                    if self.radio.scan().is_some_and(Scan::route_changed) {
                        if let Err(error) = self.start_scan().await
                            && !self.tasks.reserved()
                        {
                            self.error(&error).await?;
                        }
                    } else if retry && peer_platform_kindle::KindleWlanAddress::current().is_ok() {
                        self.next_retry = Instant::now();
                    }
                }
                Input::CheckShare => {
                    // The external share helper writes a file instead of calling IPC.
                    self.tasks.share_check = Instant::now();
                    if Path::new(HOME).join("share.json").exists() {
                        self.handoff().await?;
                    }
                }
                Input::CheckHardware => self.check_hardware().await?,
            }
        }
    }

    async fn event(&self, name: &str, fields: Value) -> io::Result<()> {
        self.ipc.event(self.generation, name, fields).await
    }

    fn new_operation(&mut self) -> io::Result<u64> {
        self.operation_serial = self
            .operation_serial
            .checked_add(1)
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(self.operation_serial)
    }

    async fn publish_unlinked_radio(&self) -> io::Result<()> {
        let event = if self.radio.blocked() {
            "radio_blocked"
        } else {
            "idle"
        };
        self.event(event, json!({})).await
    }

    async fn error(&self, cause: &io::Error) -> io::Result<()> {
        let message = match cause.kind() {
            io::ErrorKind::TimedOut => "timeout",
            io::ErrorKind::Interrupted => "cancelled",
            io::ErrorKind::PermissionDenied => "permissions",
            io::ErrorKind::NotConnected | io::ErrorKind::AddrNotAvailable => "network",
            io::ErrorKind::NotFound => "reselect",
            io::ErrorKind::InvalidInput => "check_input",
            io::ErrorKind::AlreadyExists => "finish_task",
            io::ErrorKind::Unsupported => "unsupported_action",
            _ => "retry",
        };
        self.event("error", json!({"message":message})).await
    }

    async fn request(&mut self, request: Request) -> io::Result<bool> {
        if request.id <= self.last_request || matches!(request.op, Op::Hello {}) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.last_request = request.id;
        if request.generation != self.generation
            && !matches!(
                request.op,
                Op::Shutdown {}
                    | Op::Services { .. }
                    | Op::Overlay { .. }
                    | Op::Language { .. }
                    | Op::CheckUpdate {}
                    | Op::InstallUpdate { .. }
                    | Op::Cancel { .. }
                    | Op::ConfirmExport { .. }
                    | Op::PreviewPages { .. }
            )
        {
            self.error(&io::ErrorKind::NotFound.into()).await?;
            return Ok(true);
        }
        self.event("ack", json!({"id":request.id})).await?;
        if matches!(request.op, Op::Shutdown {}) {
            return Ok(false);
        }
        if let Err(error) = self.perform(request.op).await {
            self.error(&error).await?;
        }
        Ok(true)
    }

    async fn perform(&mut self, op: Op) -> io::Result<()> {
        match op {
            Op::Language { language } => {
                store::save_language(language)?;
                let locale = language.current();
                if self.locale != locale {
                    self.overlay.stop().await;
                }
                self.language = language;
                self.locale = locale;
                self.event("language", json!({"language":language,"locale":locale}))
                    .await?;
                self.tasks.recent_dirty = true;
                self.configure_overlay(None).await
            }
            Op::CheckUpdate {} => self.start_update(None).await,
            Op::InstallUpdate { version } => self.start_update(Some(version)).await,
            Op::Discover {} => self.start_scan().await,
            Op::Services { service, enabled } => self.set_service(service, enabled).await,
            Op::Overlay { enabled } => self.configure_overlay(Some(enabled)).await,
            Op::Select { row } => {
                if self.tasks.reserved() {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                if self.tasks.choosing_recipient() {
                    let (device, _) = self
                        .radio
                        .scan()
                        .ok_or(io::ErrorKind::NotConnected)?
                        .select(row)?;
                    if let D1Authentication::Resume(peer) = device.authentication() {
                        let name = device
                            .display_name()
                            .map(str::to_owned)
                            .unwrap_or_else(|| self.aliases.name(peer));
                        return self.export_target(peer, name).await;
                    }
                }
                self.select(row)?;
                self.publish_handoff().await
            }
            Op::Pin { code } => {
                self.radio.pin(code)?;
                self.publish_handoff().await
            }
            Op::Inbox { page } => self.show_inbox(page).await,
            Op::DeleteInbox { row, page } => {
                if self.file_busy() {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                match self
                    .inbox
                    .remove_with(Path::new(INBOX), row, store::prepare_delete)
                {
                    Ok((name, size, stamp)) => {
                        self.tasks.recent_dirty = true;
                        let result = store::mark_deleted(&name, size, &stamp);
                        self.show_inbox(page).await?;
                        if result.is_err() {
                            self.event("error", json!({"message":"history_failed"}))
                                .await?;
                        }
                        Ok(())
                    }
                    Err(_) => {
                        self.show_inbox(page).await?;
                        self.event("error", json!({"message":"delete_failed"}))
                            .await
                    }
                }
            }
            Op::History { page } => self.history(page).await,
            Op::DeleteReceived { receipt, page } => {
                store::delete_received(receipt)?;
                self.tasks.recent_dirty = true;
                self.history(page).await
            }
            Op::ClearHistory {} => {
                store::clear()?;
                self.tasks.recent_dirty = true;
                self.history(0).await
            }
            Op::AutoReceive { peer, enabled } => {
                let id = aliases::parse(&peer)
                    .filter(|id| self.runtime.is_pinned(*id) && !self.forget_queue.pending(*id))
                    .ok_or(io::ErrorKind::InvalidInput)?;
                let peer = aliases::format(id);
                store::set_auto(&peer, enabled)?;
                if enabled {
                    self.automatic.insert(peer);
                } else {
                    self.automatic.remove(&peer);
                }
                self.paired(0).await
            }
            Op::SendExport { mode, pages } => self.convert(mode, pages).await,
            Op::PreviewPages { first, serial } => self.preview_pages(first, serial),
            Op::ConfirmExport { operation, allow } => self.confirm(operation, allow).await,
            Op::Browse { page } => self.files(page).await,
            Op::OpenDir { row } => {
                self.documents.enter(row)?;
                self.files(0).await
            }
            Op::Up {} => {
                self.documents.up();
                self.files(0).await
            }
            Op::ToggleBook { row } => {
                self.can_edit()?;
                let selected = match self
                    .tasks
                    .selected
                    .toggle(store::db(), &self.documents, row)
                {
                    Ok(selected) => selected,
                    Err(e) if e.kind() == io::ErrorKind::FileTooLarge => {
                        return self.event("error", json!({"message":"too_large"})).await;
                    }
                    Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
                        return self
                            .event("error", json!({"message":"invalid_selection"}))
                            .await;
                    }
                    Err(e) => return Err(e),
                };
                self.event("selection",json!({"row":row,"selected":selected,"count":self.tasks.selected.items.len(),"revision":self.tasks.selected.revision})).await
            }
            Op::Outbox { page } => self.outbox(page).await,
            Op::RemoveSelected { row, revision } => {
                self.can_edit()?;
                if revision != self.tasks.selected.revision {
                    return Err(io::ErrorKind::NotFound.into());
                }
                self.tasks.selected.remove(store::db(), row)?;
                self.outbox(row / crate::documents::PAGE_ROWS).await
            }
            Op::SendTo {
                row,
                peer,
                revision,
            } => {
                self.can_edit()?;
                let id = aliases::parse(&peer).ok_or(io::ErrorKind::InvalidInput)?;
                let (device, _) = self
                    .radio
                    .scan()
                    .ok_or(io::ErrorKind::NotConnected)?
                    .select(row)?;
                if !matches!(device.authentication(),D1Authentication::Resume(pin) if pin==id && self.runtime.is_pinned(pin))
                    || self.forget_queue.pending(id)
                    || self.tasks.selected.items.is_empty()
                    || self.tasks.selected.revision != revision
                {
                    return Err(io::ErrorKind::NotFound.into());
                }
                self.select(row)?;
                self.tasks.send_after_connect = Some((id, revision));
                self.publish_handoff().await
            }
            Op::SendSelected { peer, revision } => {
                if self.identity()?.0 != peer || revision != self.tasks.selected.revision {
                    return Err(io::ErrorKind::NotFound.into());
                }
                self.send_selected().await
            }
            Op::SendBook { row } => {
                if self.offer_id().is_some() {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                let (name, file) = self.documents.book(row)?;
                self.send_file(name, file)?;
                self.publish_file_preparing().await
            }
            Op::Accept { transfer } => {
                self.reply_offer(transfer, true)?;
                self.publish_file_preparing().await
            }
            Op::Reject { transfer } => {
                self.reply_offer(transfer, false)?;
                self.event(
                    "file_rejecting",
                    json!({"operation":self.tasks.file_operation}),
                )
                .await
            }
            Op::Cancel { operation } => self.cancel(operation).await,
            Op::Disconnect {} => self.disconnect().await,
            Op::Paired { page } => self.paired(page).await,
            Op::Rename { name } => {
                let name = name.trim();
                aliases::set_name(store::db(), name)?;
                self.local_name = name.into();
                self.event("local_name", json!({"name":self.local_name}))
                    .await?;
                if self.radio.scan().is_some() {
                    self.start_scan().await?;
                }
                Ok(())
            }
            Op::Forget { peer } => self.forget(&peer).await,
            Op::Hello {} | Op::Shutdown {} => Err(io::ErrorKind::InvalidInput.into()),
        }
    }

    async fn start_scan(&mut self) -> io::Result<()> {
        if self.radio.blocked() {
            return Err(io::Error::other(
                "previous scan cleanup could not be confirmed",
            ));
        }
        if !self.radio.idle() && self.radio.scan().is_none() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.next_retry = Instant::now() + SCAN_RETRY;
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(io::ErrorKind::InvalidData)?;
        if let Err(error) = self.close_scan().await {
            self.publish_unlinked_radio().await?;
            return Err(error);
        }
        self.finish_forgets().await?;
        let Some(options) = self
            .services
            .discovery(self.ipc.ready, !self.runtime.paired_peers().is_empty())
        else {
            return Ok(());
        };
        let scan = Scan::start(
            options,
            self.ble.clone(),
            self.runtime.clone(),
            &self.local_name,
            self.ipc.ready,
        )
        .await;
        let ble_only = match scan {
            Ok(s) => {
                let ble_only = s.lan.is_none();
                self.radio.send_scan(s);
                ble_only
            }
            Err(error) => {
                if !self.tasks.reserved() {
                    self.publish_unlinked_radio().await?;
                }
                return Err(error);
            }
        };
        self.generation = generation;
        self.event("scanning", json!({"ble_only":ble_only})).await
    }

    async fn close_scan(&mut self) -> io::Result<()> {
        if self.radio.scan().is_some() {
            let Some(Resource::Scan(scan)) = self.radio.close() else {
                unreachable!("scanning owns the discovery round");
            };
            let result = scan.close().await;
            self.radio.released(result.is_ok());
            result?;
        }
        Ok(())
    }

    async fn discovery(&mut self, event: Result<DiscoveryEvent, Error>) -> io::Result<()> {
        match event {
            Ok(update) => {
                let Some((id, device)) = self.radio.scan_mut().and_then(|s| s.apply(update)) else {
                    return Ok(());
                };
                match device {
                    Some(dev)
                        if !self.tasks.reserved()
                            && !self.tasks.choosing_recipient()
                            && matches!(dev.authentication(), D1Authentication::Resume(pin)
                                if self.runtime.is_pinned(pin) && (dev.incoming()
                                    || self.ipc.ready && self.radio.scan().is_some_and(|s| s.enabled(dev))
                                        && self.forget_queue.claim(pin))) =>
                    {
                        match self.select(id) {
                            Ok(()) => self.publish_handoff().await,
                            Err(error) => self.error(&error).await,
                        }
                    }
                    Some(dev) => self.candidate(dev).await,
                    None => self.event("candidate_lost", json!({"row":id})).await,
                }
            }
            Err(error)
                if self
                    .radio
                    .scan()
                    .is_some_and(|scan| scan.renew_after(&error)) =>
            {
                if let Err(error) = self.start_scan().await
                    && !self.tasks.reserved()
                {
                    self.error(&error).await?;
                }
                Ok(())
            }
            Err(error) => {
                if let Err(cleanup) = self.close_scan().await {
                    self.publish_unlinked_radio().await?;
                    return self.error(&cleanup).await;
                }
                if self.tasks.reserved() {
                    return Ok(());
                }
                self.publish_unlinked_radio().await?;
                self.error(&runtime_error(error)).await
            }
        }
    }

    fn select(&mut self, id: u64) -> io::Result<()> {
        let (row, link) = self
            .radio
            .scan()
            .ok_or(io::ErrorKind::NotConnected)?
            .select(id)?;
        let context = Context {
            executor: self.executor.clone(),
            forget_queue: self.forget_queue.clone(),
            power: self.power.clone(),
            inbox: INBOX.into(),
        };
        let operation = self.new_operation()?;
        let scan = self.radio.select()?;
        match Connecting::start(context, scan, (row, link)) {
            Ok(worker) => {
                self.radio.send_handoff(Handoff {
                    worker,
                    resume: match row.authentication() {
                        D1Authentication::Resume(id) => Some(id),
                        _ => None,
                    },
                    name: row.display_name().map(str::to_owned),
                    operation,
                });
                Ok(())
            }
            Err((error, scan)) => {
                self.radio.send_scan(*scan);
                Err(error)
            }
        }
    }

    async fn publish_handoff(&self) -> io::Result<()> {
        let operation = self.radio.handoff_operation();
        match self.radio.handoff_stage() {
            Some(HandoffStage::Connecting) => {
                let stage = match self.radio.handoff_peer() {
                    Some(id) if self.forget_queue.pending(id) => "forgetting",
                    Some(_) => "verifying",
                    None => "connecting",
                };
                self.event("stage", json!({"name":stage,"operation":operation}))
                    .await
            }
            Some(HandoffStage::Cancelling) => {
                self.event("stage", json!({"name":"cleaning_up","operation":operation}))
                    .await
            }
            Some(HandoffStage::Pairing(prompt)) => {
                let until = match prompt {
                    Prompt::Enter(until) | Prompt::Display(_, until) => *until,
                };
                let remaining = until.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return self
                        .event("stage", json!({"name":"connecting","operation":operation}))
                        .await;
                }
                let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
                match prompt {
                    Prompt::Enter(_) => {
                        self.event("pin", json!({"seconds":seconds,"operation":operation}))
                            .await
                    }
                    Prompt::Display(digits, _) => {
                        let code = std::str::from_utf8(&digits[..]).map_err(io::Error::other)?;
                        self.event(
                            "display_pin",
                            json!({"seconds":seconds,"code":code,"operation":operation}),
                        )
                        .await
                    }
                }
            }
            None => Ok(()),
        }
    }

    async fn connection(&mut self, update: Option<ConnectEvent>) -> io::Result<()> {
        match update {
            Some(ConnectEvent::Pin(until)) => {
                if self.radio.prompt(Prompt::Enter(until)) {
                    self.publish_handoff().await?;
                }
                Ok(())
            }
            Some(ConnectEvent::DisplayPin(digits, until)) => {
                if self.radio.prompt(Prompt::Display(digits, until)) {
                    self.publish_handoff().await?;
                }
                Ok(())
            }
            Some(ConnectEvent::Complete(result)) => {
                let pending = self.tasks.send_after_connect.take();
                let Handoff {
                    worker,
                    name,
                    resume,
                    ..
                } = self.radio.finish_handoff()?;
                let cancelled = worker.is_cancelled();
                if let Err(error) = worker.close().await {
                    if let Ok(link) = result {
                        let _ = link.close().await;
                    }
                    self.radio.released(false);
                    self.publish_unlinked_radio().await?;
                    self.error(&error).await?;
                    if self.tasks.ready.is_some() {
                        return self.export_error("pdf_radio").await;
                    }
                    return Ok(());
                }
                if let Ok(link) = result {
                    if cancelled {
                        let closed = link.close().await;
                        self.radio.released(closed.is_ok());
                        self.publish_unlinked_radio().await?;
                        if let Err(error) = closed {
                            self.error(&error).await?;
                        }
                        return Ok(());
                    }
                    let info = *link.live.info();
                    let carrier = match info.carrier {
                        Carrier::Tcp => "tcp",
                        Carrier::Quic => "quic",
                        Carrier::Gatt => "gatt",
                        Carrier::Rfcomm => "rfcomm",
                    };
                    let network = link.network.name();
                    let remembered = if let Some(name) = name {
                        self.aliases.update(store::db(), info.peer_id, name)
                    } else {
                        self.aliases.remember_platform(
                            store::db(),
                            info.peer_id,
                            link.display_platform,
                        )
                    };
                    if remembered.is_err() {
                        eprintln!("Mercury could not persist the device name");
                    }
                    self.radio.send_link(link);
                    if pending.is_none() && self.tasks.choosing_recipient() {
                        return self
                            .export_target(info.peer_id, self.aliases.name(info.peer_id))
                            .await;
                    }
                    let peer = aliases::format(info.peer_id);
                    self.event(
                        "session",
                        json!({"peer":peer,"name":self.aliases.name(info.peer_id),
                        "network":network,"carrier":carrier,"frequency":info.frequency_mhz,
                        "peer_uplink_mhz":info.peer_uplink_mhz}),
                    )
                    .await?;
                    if self.tasks.ready.is_some() {
                        return self.send_export().await;
                    }
                    // Only a current, explicit tap on this already paired identity may
                    // release a draft. Incoming connections and first pairing never do.
                    if pending == Some((info.peer_id, self.tasks.selected.revision))
                        && self.ipc.ready
                        && self.runtime.is_pinned(info.peer_id)
                        && let Err(error) = self.send_selected().await
                    {
                        self.error(&error).await?;
                    }
                    Ok(())
                } else {
                    let Err(error) = result else { unreachable!() };
                    let (error, clean) = match error {
                        HandoffError::Forgotten => {
                            self.radio.released(true);
                            self.publish_unlinked_radio().await?;
                            self.finish_forgets().await?;
                            if self.tasks.ready.is_some() {
                                return self.export_error("pdf_unpaired").await;
                            }
                            return Ok(());
                        }
                        HandoffError::Connect(error) => (error, true),
                        HandoffError::Cleanup(error) => (error, false),
                    };
                    self.radio.released(clean);
                    self.publish_unlinked_radio().await?;
                    if self.tasks.ready.is_some() {
                        return self.export_error("pdf_connect_failed").await;
                    }
                    if !cancelled || !clean {
                        if clean && let Some(id) = resume {
                            if self.forget_queue.pending(id) {
                                return self
                                    .event("error", json!({"message":"unpair_failed"}))
                                    .await;
                            }
                            if matches!(
                                error.root_cause(),
                                Error::Timeout | Error::UntrustedPeer | Error::Security(_)
                            ) {
                                return self.event("error", json!({"message":"pair_failed"})).await;
                            }
                        }
                        self.error(&runtime_error(error)).await?;
                    }
                    Ok(())
                }
            }
            None => {
                self.tasks.send_after_connect = None;
                let closed = self.radio.finish_handoff()?.worker.close().await;
                self.radio.released(closed.is_ok());
                self.publish_unlinked_radio().await?;
                if self.tasks.ready.is_some() {
                    return self.export_error("pdf_lost").await;
                }
                let error = closed
                    .err()
                    .unwrap_or_else(|| io::Error::other("handoff worker exited"));
                self.error(&error).await
            }
        }
    }

    async fn check_hardware(&mut self) -> io::Result<()> {
        self.renew_export_lease();
        if !self.radio.draining()
            && let Some(connected) = self.radio.connected_mut()
        {
            connected.file.renew(&self.power);
            let power = self.power.snapshot();
            if !connected.link.refresh_lan()
                || !connected.link.live.peer().is_live()
                || connected.file.has_lease()
                    && (power.suspend_deferral_failed || power.active_transfers == 0)
            {
                return self.link_lost().await;
            }
        }
        Ok(())
    }

    async fn link_lost(&mut self) -> io::Result<()> {
        // The session may already have queued a durable save or receipt. Keep
        // consuming its ordered updates until it confirms that it has closed.
        self.radio.lose_link();
        self.error(&io::ErrorKind::NotConnected.into()).await
    }

    async fn candidate(&self, row: Device) -> io::Result<()> {
        let mark = row
            .short_code()
            .map(|s| format!("{s:04X}"))
            .unwrap_or_default();
        let id = match row.authentication() {
            D1Authentication::Resume(id) if self.runtime.is_pinned(id) => Some(id),
            _ => None,
        };
        let name = row
            .display_name()
            .map(str::to_owned)
            .or_else(|| id.map(|peer| self.aliases.name(peer)))
            .unwrap_or_default();
        self.event(
            "candidate",
            json!({"row":row.id().1,"name":name,"mark":mark,
            "peer":id.map(aliases::format),"paired":id.is_some(),"incoming":row.incoming(),
            "forget_pending":id.is_some_and(|peer| self.forget_queue.pending(peer)),
            "enabled":self.radio.scan().is_some_and(|s| s.enabled(row)),
            "direct":row.is_wifi_direct(),"rssi":row.signal()}),
        )
        .await
    }

    async fn files(&mut self, page: usize) -> io::Result<()> {
        let current = self.documents.page(page)?;
        // A directory may shrink between swipes.
        let (page, current) = if page >= current.pages {
            let last = current.pages - 1;
            (last, self.documents.page(last)?)
        } else {
            (page, current)
        };
        let generation = self.generation;
        self.ipc
            .event(
                generation,
                "files",
                json!({"name":current.name,"page":page,"pages":current.pages,"more":current.more,"count":self.tasks.selected.items.len(),"revision":self.tasks.selected.revision}),
            )
            .await?;
        for row in current.rows {
            self.ipc
                .event(
                    generation,
                    "file_row",
                    json!({"row":row.id,"name":row.name,"directory":row.directory,"selected":self.tasks.selected.index(&current.folder,&row.name).is_some()}),
                )
                .await?;
        }
        Ok(())
    }

    async fn paired(&self, page: usize) -> io::Result<()> {
        let mut peers = self.runtime.paired_peers();
        peers.sort_unstable();
        let pages = peers.len().div_ceil(16).max(1);
        let page = page.min(pages - 1);
        let offset = page * 16;
        self.event(
            "peers",
            json!({"page":page,"pages":pages,"more":page + 1 < pages}),
        )
        .await?;
        for (peer, resume) in peers.into_iter().skip(offset).take(16) {
            let pending = self.forget_queue.pending(peer);
            self.event("peer", json!({"peer":aliases::format(peer),"name":self.aliases.name(peer),"resume":resume,
                "forget_pending":pending, "auto":!pending && self.automatic.contains(&aliases::format(peer))})).await?;
        }
        Ok(())
    }

    async fn forget(&mut self, peer: &str) -> io::Result<()> {
        let id = aliases::parse(peer).ok_or(io::ErrorKind::InvalidInput)?;
        if self.radio.connected().is_some() || self.radio.handing_off() || self.tasks.reserved() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if !self.runtime.is_pinned(id) {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.forget_queue.request(id)?;
        self.paired(0).await?;
        if self.ipc.ready {
            self.start_scan().await?;
        }
        Ok(())
    }

    async fn finish_forgets(&mut self) -> io::Result<()> {
        for id in self.forget_queue.confirmed() {
            self.runtime.revoke(id).await.map_err(runtime_error)?;
            let peer = aliases::format(id);
            self.forget_queue.finish(id)?;
            self.automatic.remove(&peer);
            self.aliases.forget(id);
            if self.ipc.ready {
                self.event("forgotten", json!({"peer":peer})).await?;
            }
        }
        Ok(())
    }

    fn command(&self, command: Command) -> io::Result<()> {
        if self.radio.draining() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        self.radio
            .connected()
            .ok_or(io::ErrorKind::NotConnected)?
            .link
            .session
            .command(command)
    }

    fn file_command(&mut self, command: Command) -> io::Result<()> {
        if self.radio.draining() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let operation = self.new_operation()?;
        let connected = self
            .radio
            .connected_mut()
            .ok_or(io::ErrorKind::NotConnected)?;
        connected
            .file
            .send(command, &connected.link.session, &self.power)?;
        self.tasks.file_operation = Some(operation);
        Ok(())
    }

    fn offer_id(&self) -> Option<&str> {
        self.radio.connected()?.file.offer_id()
    }

    fn file_busy(&self) -> bool {
        self.radio
            .connected()
            .is_some_and(|connected| connected.file.busy())
    }

    fn batch_count(&self) -> usize {
        self.radio
            .connected()
            .map_or(0, |c| c.file.batch_count(self.tasks.outgoing.len()))
    }

    async fn publish_file_preparing(&self) -> io::Result<()> {
        let transfer = self.tasks.active.as_ref();
        self.event(
            "file_preparing",
            json!({"name":transfer.map(|t| &t.name),"batch":self.batch_count(), "received":transfer.is_some_and(|t| t.received),"operation":self.tasks.file_operation}),
        )
        .await
    }

    async fn incoming_offer(
        &mut self,
        offer: mercury_core::Offer,
        batch_count: usize,
    ) -> io::Result<()> {
        // Core gives its single file slot to this offer. A locally queued send
        // may hold a power guard while its busy response is still pending.
        match self.file_flow_mut().offer(offer.id.clone(), batch_count) {
            IncomingOffer::Opened => {}
            IncomingOffer::DeferredSend => {
                self.tasks.defer_send();
                self.tasks.progress = 0;
            }
            IncomingOffer::Ignored => return Ok(()),
        }
        self.tasks.file_operation = Some(self.new_operation()?);
        let (id, peer) = self.identity()?;
        self.tasks.active = Some(store::Transfer {
            name: offer.name.clone(),
            peer,
            size: offer.size,
            received: true,
        });
        if self.automatic.contains(&id) && self.reply_offer(offer.id.clone(), true).is_ok() {
            return self.publish_file_preparing().await;
        }
        if !self.ipc.ready {
            tasks::show_window();
        }
        self.event(
            "file_offer",
            json!({"transfer":offer.id,"name":offer.name,"batch":batch_count,"size":offer.size,"operation":self.tasks.file_operation}),
        )
        .await
    }

    fn file_stage(&self) -> Option<Value> {
        let (id, stage) = self.radio.connected()?.file.stage()?;
        let transfer = self.tasks.active.as_ref();
        let name = transfer.map(|file| &file.name);
        let operation = self.tasks.file_operation;
        Some(if stage == "streaming" {
            json!({"transfer":id,"stage":stage,"name":name,"bytes":self.tasks.progress,"size":transfer.map(|file|file.size),"operation":operation})
        } else {
            json!({"transfer":id,"stage":stage,"name":name,"operation":operation})
        })
    }

    async fn publish_file_stage(&self) -> io::Result<()> {
        if let Some(stage) = self.file_stage() {
            self.event("file_stage", stage).await?;
        }
        Ok(())
    }

    fn file_flow_mut(&mut self) -> &mut file_flow::FileFlow {
        &mut self
            .radio
            .connected_mut()
            .expect("file update requires a session")
            .file
    }

    fn reply_offer(&mut self, id: String, accept: bool) -> io::Result<()> {
        if self.radio.draining() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let connected = self.radio.connected_mut().ok_or(io::ErrorKind::NotFound)?;
        connected
            .file
            .reply(id, accept, &connected.link.session, &self.power)
    }

    async fn update(&mut self, update: Option<Update>) -> io::Result<()> {
        match update {
            Some(Update::Waiting) => {
                if !self.file_flow_mut().waiting() {
                    return Ok(());
                }
                self.publish_waiting().await
            }
            Some(Update::WaitingForBatch { count, size }) => {
                if !self.file_flow_mut().waiting_for_batch() {
                    return Ok(());
                }
                let first = self.tasks.active.take().ok_or(io::ErrorKind::InvalidData)?;
                self.tasks.active = Some(store::Transfer {
                    name: format!("{count} files"),
                    peer: first.peer.clone(),
                    size,
                    received: false,
                });
                self.tasks.outgoing.push_front(first);
                self.publish_waiting().await
            }
            Some(Update::BatchApproved) => {
                if self.file_flow_mut().batch_approved() {
                    self.tasks.active = Some(
                        self.tasks
                            .outgoing
                            .pop_front()
                            .ok_or(io::ErrorKind::InvalidData)?,
                    );
                    self.publish_waiting().await?;
                }
                Ok(())
            }
            Some(Update::Receiving(offer)) => {
                if !self.file_flow_mut().receive() {
                    return Ok(());
                }
                let (_, peer) = self.identity()?;
                self.tasks.progress = 0;
                self.tasks.active = Some(store::Transfer {
                    name: offer.name,
                    peer,
                    size: offer.size,
                    received: true,
                });
                self.publish_file_preparing().await
            }
            Some(Update::Offer(offer)) => self.incoming_offer(offer, 0).await,
            Some(Update::BatchOffer { summary, names, .. }) => {
                self.incoming_offer(summary, names.len()).await
            }
            Some(Update::Progress { id, bytes, size }) => {
                let file = &mut self
                    .radio
                    .connected_mut()
                    .expect("file update requires a session")
                    .file;
                if file.stage() != Some((id.as_str(), "streaming")) || bytes < self.tasks.progress {
                    return Ok(());
                }
                self.tasks.progress = bytes;
                if file.progress_due(bytes == size) {
                    let name = self.tasks.active.as_ref().map(|t| t.name.as_str());
                    self.event(
                        "file_progress",
                        json!({"transfer":id,"bytes":bytes,"size":size,"name":name}),
                    )
                    .await?;
                }
                Ok(())
            }
            Some(Update::OpeningPipe { id }) => {
                if self.file_flow_mut().open_pipe(id) {
                    self.publish_file_stage().await?;
                }
                Ok(())
            }
            Some(Update::Streaming { id, offset }) => {
                if self.file_flow_mut().stream(id) {
                    self.tasks.progress = offset;
                    self.publish_file_stage().await?;
                }
                Ok(())
            }
            Some(Update::Verifying { id }) => {
                if self.file_flow_mut().verify(id) {
                    self.publish_file_stage().await?;
                }
                Ok(())
            }
            Some(Update::AwaitingReceipt { id }) => {
                if self.file_flow_mut().await_receipt(id) {
                    self.publish_file_stage().await?;
                }
                Ok(())
            }
            Some(Update::Saved(path)) => {
                let more = self.file_flow_mut().saved();
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("book");
                if let Some(t) = &mut self.tasks.active {
                    t.name = name.into();
                }
                self.record("saved");
                let resumed = if more {
                    false
                } else {
                    self.tasks.file_operation = None;
                    self.tasks.restore_send()
                };
                let operation = if more {
                    self.tasks.file_operation
                } else {
                    None
                };
                self.event(
                    "file_saved",
                    json!({"name":name,"more":more,"operation":operation}),
                )
                .await?;
                if resumed {
                    self.publish_file_preparing().await?;
                }
                Ok(())
            }
            Some(Update::Published(_)) => unreachable!("Kindle uses filesystem publication"),
            Some(Update::Sent(name)) => {
                if self.tasks.sending_draft {
                    if self.record_draft_sent().is_err() {
                        // Never pop the wrong item if the first commit failed.
                        self.tasks.sending_draft = false;
                        self.event("error", json!({"message":"outbox_failed"}))
                            .await?;
                    }
                    self.event("draft",json!({"count":self.tasks.selected.items.len(),"revision":self.tasks.selected.revision})).await?;
                } else {
                    self.record("sent");
                }
                if let Some(next) = self.tasks.outgoing.pop_front() {
                    self.radio
                        .connected_mut()
                        .expect("file update requires a session")
                        .file
                        .next_file();
                    self.tasks.progress = 0;
                    self.event("sending", json!({"count":self.tasks.outgoing.len()+1,"operation":self.tasks.file_operation}))
                        .await?;
                    self.tasks.active = Some(next);
                    return Ok(());
                }
                self.radio
                    .connected_mut()
                    .expect("file update requires a session")
                    .file
                    .finish();
                self.tasks.sending_draft = false;
                self.tasks.file_operation = None;
                self.event("file_sent", json!({"name":name})).await
            }
            Some(Update::TransferError(message)) => {
                self.tasks.sending_draft = false;
                self.tasks.outgoing.clear();
                self.record(match message.as_str() {
                    "cancelled" => "cancelled",
                    "rejected" => "rejected",
                    "outcome_unknown" | "saved_with_teardown_error" => "outcome_unknown",
                    _ => "failed",
                });
                self.radio
                    .connected_mut()
                    .expect("file update requires a session")
                    .file
                    .finish();
                self.tasks.file_operation = None;
                let resumed = self.tasks.restore_send();
                self.event("file_error", json!({"message":message})).await?;
                if resumed {
                    self.publish_file_preparing().await?;
                }
                Ok(())
            }
            Some(Update::Error(message)) => {
                if message == "busy" && self.file_flow_mut().queued_send_busy() {
                    self.record_deferred_send("failed");
                }
                self.event("error", json!({"message":message})).await
            }
            Some(Update::Closed) | None => {
                if self.file_busy() {
                    self.event("file_error", json!({"message":"outcome_unknown"}))
                        .await?;
                }
                self.disconnect().await
            }
        }
    }

    async fn cancel(&mut self, operation: u64) -> io::Result<()> {
        match cancel_target(
            operation,
            self.tasks.file_operation,
            self.radio.handoff_operation(),
            self.tasks.export_operation,
        ) {
            Some(CancelTarget::File) if self.file_busy() && !self.radio.draining() => {
                self.command(Command::Cancel)
            }
            Some(CancelTarget::Export) if self.tasks.worker.is_some() => {
                self.tasks.cancel_worker();
                Ok(())
            }
            Some(CancelTarget::Handoff) | Some(CancelTarget::Export)
                if self.tasks.ready.is_some() =>
            {
                self.radio.cancel_handoff();
                self.publish_handoff().await?;
                self.export_error("send_cancelled").await
            }
            Some(CancelTarget::Handoff) => {
                self.radio.cancel_handoff();
                self.publish_handoff().await
            }
            Some(CancelTarget::Export) => self.export_error("send_cancelled").await,
            _ => Ok(()),
        }
    }

    async fn disconnect(&mut self) -> io::Result<()> {
        if let Err(error) = self.close_radio().await {
            self.error(&error).await?;
        }
        self.next_retry = Instant::now();
        self.publish_unlinked_radio().await
    }

    async fn close_radio(&mut self) -> io::Result<()> {
        self.record("outcome_unknown");
        self.record_deferred_send("outcome_unknown");
        self.tasks.file_operation = None;
        self.tasks.outgoing.clear();
        self.tasks.sending_draft = false;
        self.tasks.send_after_connect = None;
        self.tasks.clear_export();
        self.tasks.release_export_lease();
        let resource = self.radio.close();
        let direct = matches!(&resource, Some(Resource::Link(connected)) if connected.link.network == Network::P2p);
        let closed = match resource {
            Some(Resource::Scan(scan)) => scan.close().await,
            Some(Resource::Handoff(handoff)) => handoff.worker.close().await,
            Some(Resource::Link(connected)) => {
                let radio = connected.link.close().await;
                drop(connected.file);
                radio
            }
            None if self.radio.blocked() => {
                return Err(io::Error::other("radio cleanup could not be confirmed"));
            }
            None => return Ok(()),
        };
        let released = closed.is_ok()
            || direct
                && closed.as_ref().is_err_and(|error| {
                    error.kind() == io::ErrorKind::NotConnected
                        && group_released(
                            Path::new("/sys/class/net/p2p0"),
                            Path::new("/var/run/peer-connection-kindle-group"),
                        )
                });
        self.radio.released(released);
        closed
    }

    async fn cleanup(&mut self) -> io::Result<()> {
        let radio = self.close_radio().await;
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let status = self.power.snapshot();
            if status.active_transfers == 0 && !status.cleanup_pending {
                return radio;
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            tokio::time::sleep_until((Instant::now() + HARDWARE_CHECK).min(deadline).into()).await;
        }
    }
}

fn group_released(interface: &Path, lease: &Path) -> bool {
    [interface, lease].iter().all(|path| {
        std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_cancel_does_not_target_a_replacement_or_other_scope() {
        assert_eq!(
            cancel_target(10, Some(10), Some(20), Some(30)),
            Some(CancelTarget::File)
        );
        assert_eq!(
            cancel_target(20, Some(10), Some(20), Some(30)),
            Some(CancelTarget::Handoff)
        );
        assert_eq!(
            cancel_target(30, Some(10), Some(20), Some(30)),
            Some(CancelTarget::Export)
        );
        assert_eq!(cancel_target(10, Some(11), Some(20), Some(30)), None);
        assert_eq!(cancel_target(20, Some(11), None, Some(30)), None);
        assert_eq!(cancel_target(30, Some(11), Some(20), Some(31)), None);
    }

    /// Real on-device service and SQLite, with a fresh identity under a
    /// private temporary directory. No radio discovery, enrollment or UI.
    #[test]
    #[ignore]
    fn device_idle_service() {
        use rustix::net;
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let cwd = std::env::current_dir().unwrap();
        assert!(
            cwd.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mercury-test.")
        );
        assert_eq!(HOME, ".");
        std::fs::write("mock-overlay","#!/bin/sh\n[ \"$1\" = --managed ] || exit 1\necho started >> watch.log\nprintf 1\nexec sleep 60\n").unwrap();
        std::fs::set_permissions("mock-overlay", std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create("runtime")
            .unwrap();
        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
        );
        rt.block_on(async {
            let server = Server::start(Path::new(HOME)).unwrap();
            store::init().unwrap();
            store::set_overlay(false).unwrap();
            assert!(!store::overlay_enabled().unwrap());
            let mut app = App::open(server, rt.clone(), 0).unwrap();
            let ui = tokio::task::spawn_blocking(move || {
                let addr = net::SocketAddrUnix::new(cwd.join("mercury.sock")).unwrap();
                for lap in 0..2 {
                    // This test client shares the service process. Match the GTK
                    // client's CLOEXEC so the spawned watcher cannot keep it open.
                    let fd = net::socket_with(
                        net::AddressFamily::UNIX,
                        net::SocketType::SEQPACKET,
                        net::SocketFlags::CLOEXEC,
                        None,
                    )
                    .unwrap();
                    net::connect(&fd, &addr).unwrap();
                    net::sockopt::set_socket_timeout(
                        &fd,
                        net::sockopt::Timeout::Recv,
                        Some(Duration::from_secs(3)),
                    )
                    .unwrap();
                    let request = |id, op| {
                        let req = json!({"v":1,"gen":0,"id":id,"op":op}).to_string();
                        net::send(&fd, req.as_bytes(), net::SendFlags::empty()).unwrap();
                    };
                    let expect = |what: &str| {
                        let mut buf = [0u8; 512];
                        let (n, _) = net::recv(&fd, &mut buf[..], net::RecvFlags::empty())
                            .unwrap_or_else(|e| panic!("missing {what}: {e}"));
                        let packet = serde_json::from_slice::<Value>(&buf[..n]).unwrap();
                        assert_eq!(packet["event"], what);
                        packet
                    };
                    request(1, "hello");
                    expect("hello");
                    expect("idle");
                    assert_eq!(expect("overlay")["enabled"], lap == 1);
                    let services = expect("services");
                    assert_eq!(services["wifi_active"], false);
                    assert_eq!(services["bluetooth_active"], false);
                    assert_eq!(services["exporting"], false);
                    expect("recent");
                    let toggle =
                        json!({"v":1,"gen":0,"id":2,"op":"overlay","enabled":lap==0}).to_string();
                    net::send(&fd, toggle.as_bytes(), net::SendFlags::empty()).unwrap();
                    expect("ack");
                    if lap == 1 {
                        let button = expect("overlay");
                        assert_eq!(button["enabled"], false);
                        assert_eq!(button["starting"], false);
                        assert_eq!(
                            std::fs::read_to_string("watch.log")
                                .unwrap()
                                .lines()
                                .count(),
                            1
                        );
                        request(3, "shutdown");
                        expect("ack");
                    } else {
                        assert_eq!(expect("overlay")["starting"], true);
                        assert_eq!(expect("overlay")["enabled"], true);
                        drop(fd);
                        for line in std::fs::read_to_string("/proc/self/status")
                            .unwrap()
                            .lines()
                            .filter(|s| s.starts_with("VmRSS:"))
                        {
                            println!("detached test process {line}");
                        }
                    }
                }
            });
            // No real discovery or changes to the installed agent's radio state.
            tokio::time::timeout(Duration::from_secs(13), app.drive(false))
                .await
                .unwrap()
                .unwrap();
            ui.await.unwrap();
            assert!(app.radio.idle());
            assert!(!store::overlay_enabled().unwrap());
            app.cleanup().await.unwrap();
        });
    }

    #[test]
    fn lost_group_requires_confirmed_cleanup_before_returning_to_idle() {
        let dir = tempfile::tempdir().unwrap();
        let interface = dir.path().join("p2p0");
        let lease = dir.path().join("lease");
        assert!(group_released(&interface, &lease));
        std::fs::create_dir(&lease).unwrap();
        assert!(!group_released(&interface, &lease));
        std::fs::remove_dir(&lease).unwrap();
        std::os::unix::fs::symlink("missing", &interface).unwrap();
        assert!(!group_released(&interface, &lease));
    }
}
