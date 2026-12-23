mod aliases;
mod annotations;
mod connection;
mod discovery;
mod export;
mod overlay;
mod services;
mod store;
mod tasks;

use std::{
    future::pending,
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use demo_core::{Command, Update};
use peer_platform::D1Authentication;
use peer_platform_kindle::{KindleBleDriver, KindlePowerManager, KindleTransferGuard};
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
use connection::{ConnectEvent, Connecting, Context, Link, runtime_error};
use discovery::Scan;

const DOCUMENTS: &str = "/mnt/us/documents";
const INBOX: &str = "/mnt/us/documents/Mercury";
#[cfg(test)]
const HOME: &str = ".";
#[cfg(not(test))]
const HOME: &str = "/pdata/mercury";
const HELPER: &str = "/pdata/.mercury/mercury-ble";
const TICK: Duration = Duration::from_millis(150);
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
        let loop_result = app.drive().await;
        app.overlay.stop().await;
        let _ = std::fs::remove_file(pid_path);
        let _ = std::fs::remove_file(home.join("mercury.sock"));
        app.tasks.cancel_worker();
        let cleanup = app.cleanup().await;
        if cleanup.is_err() {
            let _ = app
                .event("error", json!({"message":"请检查无线网络是否恢复"}))
                .await;
        }
        let _ = app.event("closed", json!({})).await;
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
    ble: Arc<KindleBleDriver>,
    power: Arc<KindlePowerManager>,
    documents: Browser,
    inbox: crate::documents::Inbox,
    local_name: String,
    selected_name: Option<String>,
    aliases_path: PathBuf,
    aliases: Aliases,
    generation: u64,
    last_request: u64,
    scan: Option<Scan>,
    next_retry: Instant,
    scan_cleanup_failed: bool,
    connecting: Option<Connecting>,
    live: Option<Link>,
    transfer: Option<KindleTransferGuard>,
    pending_offer: Option<String>,
    last_progress: Option<Instant>,
    tasks: tasks::Tasks,
    overlay: overlay::Overlay,
    services: services::Services,
    last_services: Option<services::Status>,
    release_idle: bool,
    automatic: std::collections::BTreeSet<String>,
}

enum Input {
    Request(io::Result<Request>),
    Connecting(Option<ConnectEvent>),
    Connected(Option<Update>),
    Discovery(Result<DiscoveryEvent, Error>),
    Export(Result<export::Product, &'static str>),
    Tick,
    Overlay(bool),
    Signal,
}

impl App {
    fn open(ipc: Server, executor: Arc<Runtime>, last_request: u64) -> io::Result<Self> {
        let aliases_path = Path::new(HOME).join("remote-names.json");
        let aliases = Aliases::load(&aliases_path)?;
        let runtime =
            PeerRuntime::open_compact(Path::new(HOME).join("runtime")).map_err(runtime_error)?;
        let mut tasks = tasks::Tasks::default();
        tasks.selected = crate::documents::Draft::load(Path::new(HOME))?;
        Ok(Self {
            ipc,
            executor,
            runtime,
            local_name: aliases::local_name(Path::new(HOME)),
            selected_name: None,
            aliases_path,
            aliases,
            ble: Arc::new(KindleBleDriver::new(HELPER.into())?),
            power: Arc::new(KindlePowerManager::start()?),
            documents: Browser::open(Path::new(DOCUMENTS))?,
            inbox: Default::default(),
            last_request,
            generation: 0,
            scan: None,
            next_retry: Instant::now(),
            scan_cleanup_failed: false,
            connecting: None,
            live: None,
            transfer: None,
            pending_offer: None,
            last_progress: None,
            tasks,
            overlay: overlay::Overlay::default(),
            automatic: store::automatic()?,
            services: store::services()?,
            last_services: None,
            release_idle: false,
        })
    }

    async fn drive(&mut self) -> io::Result<()> {
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            self.publish_services().await?;
            let retry = self.scan.is_none()
                && self.live.is_none()
                && self.connecting.is_none()
                && !self.scan_cleanup_failed
                && (self.ipc.ready || self.services.wifi || self.services.bluetooth);
            let input = tokio::select! {
                biased;
                _ = terminate.recv() => Input::Signal,
                _ = interrupt.recv() => Input::Signal,
                ready = self.overlay.next() => Input::Overlay(ready),
                request = self.ipc.recv() => Input::Request(request),
                update = async {
                    if let Some(connection) = &mut self.connecting { connection.events.recv().await }
                    else { pending().await }
                } => Input::Connecting(update),
                update = async {
                    if let Some(link) = &mut self.live { link.session.next().await }
                    else { pending().await }
                } => Input::Connected(update),
                finished=async {
                    if let Some(worker)=&mut self.tasks.worker { worker.await.unwrap_or(Err("导出中断")) }
                    else {pending().await}
                }=>Input::Export(finished),
                event = async {
                    if let Some(scan)=&mut self.scan { scan.events.next_event().await }
                    else {pending().await}
                } => Input::Discovery(event),
                _ = tokio::time::sleep_until(self.next_retry.into()), if retry => {
                    self.next_retry = Instant::now() + Duration::from_secs(6);
                    let _ = self.start_scan().await;
                    continue;
                }
                _ = tick.tick(), if self.scan.is_some() || self.live.is_some() || self.ipc.ready || self.tasks.reserved() => Input::Tick,
            };
            match input {
                Input::Signal => return Ok(()),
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
                        self.release_idle = false;
                        self.snapshot().await?;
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
                        self.ipc.detach();
                        self.tasks.detach();
                        self.release_idle =
                            self.live.is_some() && !(self.services.wifi && self.services.bluetooth);
                        if let Some(connector) = &self.connecting
                            && self.tasks.ready.is_none()
                        {
                            connector.cancel();
                        }
                        self.close_scan().await?;
                        let _ = self.start_scan().await;
                    }
                },
                Input::Export(result) => self.finish_export(result).await?,
                Input::Connecting(update) => {
                    self.connection(update).await?;
                    // Closing during pairing cancels the connector. Re-arm trusted
                    // standby only after the SDK has released its discovery round.
                    if !self.ipc.ready
                        && self.connecting.is_none()
                        && self.live.is_none()
                        && self.scan.is_none()
                    {
                        let _ = self.start_scan().await;
                    }
                }
                Input::Connected(update) => self.update(update).await?,
                Input::Discovery(event) => self.discovery(event).await?,
                Input::Tick => self.tick().await?,
            }
        }
    }

    async fn event(&self, name: &str, fields: Value) -> io::Result<()> {
        self.ipc.event(self.generation, name, fields).await
    }

    async fn error(&self, cause: &io::Error) -> io::Result<()> {
        let message = match cause.kind() {
            io::ErrorKind::TimedOut => "操作超时",
            io::ErrorKind::Interrupted => "操作已取消",
            io::ErrorKind::PermissionDenied => "请检查设备配对和无线权限",
            io::ErrorKind::NotConnected | io::ErrorKind::AddrNotAvailable => "网络不可用",
            io::ErrorKind::NotFound => "请刷新后重新选择",
            io::ErrorKind::InvalidInput => "请检查输入",
            io::ErrorKind::AlreadyExists => "请先完成当前操作",
            io::ErrorKind::Unsupported => "设备暂不支持此操作",
            _ => "操作失败，请重试",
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
                Op::Shutdown {} | Op::Services { .. } | Op::Overlay { .. }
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
            Op::Discover {} => self.start_scan().await,
            Op::Services { service, enabled } => self.set_service(service, enabled).await,
            Op::Overlay { enabled } => self.configure_overlay(Some(enabled)).await,
            Op::Select { row } => {
                if self.tasks.reserved() {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                if self.tasks.choosing_recipient() {
                    let device = self
                        .scan
                        .as_ref()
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
                self.event("stage", json!({"name":"connecting"})).await
            }
            Op::Pin { code } => self
                .connecting
                .as_mut()
                .ok_or(io::ErrorKind::NotConnected)?
                .code(code),
            Op::Inbox { page } => self.show_inbox(page).await,
            Op::DeleteInbox { row, page } => {
                if self.tasks.active.is_some() || self.pending_offer.is_some() {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                match self.inbox.remove(Path::new(INBOX), row) {
                    Ok((name, size, stamp)) => {
                        self.tasks.recent_dirty = true;
                        let result = store::mark_deleted(&name, size, &stamp);
                        self.show_inbox(page).await?;
                        if result.is_err() {
                            self.event("error", json!({"message":"文件已删除，历史记录未更新"}))
                                .await?;
                        }
                        Ok(())
                    }
                    Err(_) => {
                        self.show_inbox(page).await?;
                        self.event(
                            "error",
                            json!({"message":"文件已变更或不可删除，请重新选择"}),
                        )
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
                    .filter(|id| self.runtime.is_pinned(*id))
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
            Op::SendExport { mode } => self.convert(mode).await,
            Op::ConfirmExport { allow } => self.confirm(allow).await,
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
                let selected =
                    match self
                        .tasks
                        .selected
                        .toggle(Path::new(HOME), &self.documents, row)
                    {
                        Ok(selected) => selected,
                        Err(e) if e.kind() == io::ErrorKind::FileTooLarge => {
                            return self
                                .event("error", json!({"message":"文件超过 1 GiB"}))
                                .await;
                        }
                        Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
                            return self
                                .event("error", json!({"message":"请选择非空文件，每次最多 64 个"}))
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
                self.tasks.selected.remove(Path::new(HOME), row)?;
                self.outbox(row / crate::documents::PAGE_ROWS).await
            }
            Op::SendTo {
                row,
                peer,
                revision,
            } => {
                self.can_edit()?;
                let id = aliases::parse(&peer).ok_or(io::ErrorKind::InvalidInput)?;
                let device = self
                    .scan
                    .as_ref()
                    .ok_or(io::ErrorKind::NotConnected)?
                    .select(row)?;
                if !matches!(device.authentication(),D1Authentication::Resume(pin) if pin==id && self.runtime.is_pinned(pin))
                    || self.tasks.selected.items.is_empty()
                    || self.tasks.selected.revision != revision
                {
                    return Err(io::ErrorKind::NotFound.into());
                }
                self.select(row)?;
                self.tasks.send_after_connect = Some((id, revision));
                self.event("stage", json!({"name":"connecting"})).await
            }
            Op::SendSelected { peer, revision } => {
                if self.identity()?.0 != peer || revision != self.tasks.selected.revision {
                    return Err(io::ErrorKind::NotFound.into());
                }
                self.send_selected().await
            }
            Op::SendBook { row } => {
                if self.pending_offer.is_some() {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                let (name, file) = self.documents.book(row)?;
                self.send_file(name, file)
            }
            Op::Accept { transfer } => self.reply_offer(transfer, true),
            Op::Reject { transfer } => self.reply_offer(transfer, false),
            Op::Cancel {} => self.cancel().await,
            Op::Disconnect {} => self.disconnect().await,
            Op::Paired { page } => self.paired(page).await,
            Op::Rename { name } => {
                let name = name.trim();
                aliases::set_name(Path::new(HOME), name)?;
                self.local_name = name.into();
                self.event("local_name", json!({"name":self.local_name}))
                    .await?;
                if self.scan.is_some() {
                    self.start_scan().await?;
                }
                Ok(())
            }
            Op::Forget { peer } => self.forget(&peer).await,
            Op::Hello {} | Op::Shutdown {} => Err(io::ErrorKind::InvalidInput.into()),
        }
    }

    async fn start_scan(&mut self) -> io::Result<()> {
        if self.scan_cleanup_failed {
            return Err(io::Error::other(
                "previous scan cleanup could not be confirmed",
            ));
        }
        if self.connecting.is_some() || self.live.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.next_retry = Instant::now() + Duration::from_secs(6);
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(io::ErrorKind::InvalidData)?;
        self.close_scan().await?;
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
        match scan {
            Ok(s) => self.scan = Some(s),
            Err(error) => {
                if !self.tasks.reserved() {
                    self.event("idle", json!({})).await?;
                }
                return Err(error);
            }
        }
        self.generation = generation;
        self.event("scanning", json!({})).await
    }

    async fn close_scan(&mut self) -> io::Result<()> {
        if let Some(scan) = self.scan.take() {
            let closed = scan.close().await;
            self.scan_cleanup_failed |= closed.is_err();
            closed?;
        }
        Ok(())
    }

    async fn discovery(&mut self, event: Result<DiscoveryEvent, Error>) -> io::Result<()> {
        match event {
            Ok(update) => {
                let Some((id, device)) = self.scan.as_mut().and_then(|s| s.apply(update)) else {
                    return Ok(());
                };
                match device {
                    Some(dev)
                        if !self.tasks.reserved()
                            && !self.tasks.choosing_recipient()
                            && dev.incoming()
                            && matches!(dev.authentication(), D1Authentication::Resume(pin) if self.runtime.is_pinned(pin)) =>
                    {
                        self.select(id)?;
                        self.event("stage", json!({"name":"connecting"})).await
                    }
                    Some(dev) => self.candidate(dev).await,
                    None => self.event("candidate_lost", json!({"row":id})).await,
                }
            }
            Err(Error::Timeout) => {
                if let Err(error) = self.start_scan().await
                    && !self.tasks.reserved()
                {
                    self.error(&error).await?;
                }
                Ok(())
            }
            Err(error) => {
                self.close_scan().await?;
                if self.tasks.reserved() {
                    return Ok(());
                }
                self.event("idle", json!({})).await?;
                self.error(&runtime_error(error)).await
            }
        }
    }

    fn select(&mut self, id: u64) -> io::Result<()> {
        let row = self
            .scan
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected)?
            .select(id)?;
        let context = Context {
            executor: self.executor.clone(),
            power: self.power.clone(),
            inbox: INBOX.into(),
        };
        self.selected_name = row.display_name().map(str::to_owned);
        let scan = self.scan.take().expect("selected scan");
        self.connecting = Some(Connecting::start(context, scan, row)?);
        Ok(())
    }

    async fn connection(&mut self, update: Option<ConnectEvent>) -> io::Result<()> {
        match update {
            Some(ConnectEvent::Pin(seconds)) => {
                self.connecting
                    .as_mut()
                    .expect("handoff worker")
                    .request_code();
                self.event("pin", json!({"seconds":seconds})).await
            }
            Some(ConnectEvent::DisplayPin(digits, seconds)) => {
                let code = std::str::from_utf8(&digits[..]).map_err(io::Error::other)?;
                self.event("display_pin", json!({"seconds":seconds,"code":code}))
                    .await
            }
            Some(ConnectEvent::Complete(result)) => {
                let pending = self.tasks.send_after_connect.take();
                let connecting = self.connecting.take().expect("handoff worker");
                let cancelled = connecting.is_cancelled();
                connecting.close().await?;
                if let Ok(link) = result {
                    if cancelled {
                        link.close().await?;
                        return self.event("idle", json!({})).await;
                    }
                    let info = *link.live.info();
                    let carrier = match info.carrier {
                        Carrier::Tcp => "tcp",
                        Carrier::Quic => "quic",
                        Carrier::Gatt => "gatt",
                        Carrier::Rfcomm => "rfcomm",
                    };
                    let network = link.network.name();
                    let remembered = if let Some(name) = self.selected_name.take() {
                        self.aliases
                            .update(&self.aliases_path, info.peer_id, Some(name))
                    } else {
                        self.aliases.remember_platform(
                            &self.aliases_path,
                            info.peer_id,
                            link.display_platform,
                        )
                    };
                    if remembered.is_err() {
                        eprintln!("Mercury could not persist the device name");
                    }
                    self.live = Some(*link);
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
                    self.event("idle", json!({})).await?;
                    if self.tasks.ready.is_some() {
                        return self.export_error("PDF 已生成，连接失败，请重新分享").await;
                    }
                    if let Err(error) = result
                        && !cancelled
                    {
                        self.error(&runtime_error(error)).await?;
                    }
                    Ok(())
                }
            }
            None => {
                self.tasks.send_after_connect = None;
                if let Some(connecting) = self.connecting.take() {
                    connecting.close().await?;
                }
                if self.tasks.ready.is_some() {
                    self.event("idle", json!({})).await?;
                    return self.export_error("PDF 已生成，连接中断，请重新分享").await;
                }
                self.error(&io::Error::other("handoff worker exited"))
                    .await?;
                self.event("idle", json!({})).await
            }
        }
    }

    async fn tick(&mut self) -> io::Result<()> {
        if self.tasks.ready.is_some() {
            self.connect_export().await?;
        }
        if self.ipc.ready && self.tasks.recent_dirty {
            self.recent().await?;
        }
        if self.ipc.ready
            && self.services.export
            && self.tasks.share_check.elapsed() >= Duration::from_secs(2)
        {
            self.tasks.share_check = Instant::now();
            if Path::new(HOME).join("share.json").exists() {
                self.handoff().await?;
            }
        }
        if self.transfer.is_some()
            && self.tasks.lease_started.elapsed() >= Duration::from_secs(10 * 60)
        {
            if let Ok(lease) = self.power.acquire_transfer(TRANSFER_BUDGET) {
                self.transfer = Some(lease);
                self.tasks.lease_started = Instant::now();
            }
        }
        if self.release_idle
            && !self.ipc.ready
            && self.transfer.is_none()
            && self.tasks.active.is_none()
            && !self.tasks.reserved()
            && self.pending_offer.is_none()
        {
            return self.disconnect().await;
        }
        if let Some(link) = &self.live {
            let power = self.power.snapshot();
            if !link.refresh_lan()
                || !link.live.peer().is_live()
                || self.transfer.is_some()
                    && (power.suspend_deferral_failed || power.active_transfers == 0)
            {
                self.error(&io::ErrorKind::NotConnected.into()).await?;
                self.disconnect().await?;
            }
            return Ok(());
        }
        Ok(())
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
            .unwrap_or_else(|| format!("附近设备 {mark}"));
        self.event(
            "candidate",
            json!({"row":row.id().1,"name":name,"mark":mark,
            "peer":id.map(aliases::format),"paired":id.is_some(),"incoming":row.incoming(),
            "enabled":discovery::enabled(row),"rssi":row.signal()}),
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
            self.event("peer", json!({"peer":aliases::format(peer),"name":self.aliases.name(peer),"resume":resume,"auto":self.automatic.contains(&aliases::format(peer))})).await?;
        }
        Ok(())
    }

    async fn forget(&mut self, peer: &str) -> io::Result<()> {
        let id = aliases::parse(peer).ok_or(io::ErrorKind::InvalidInput)?;
        if self.live.is_some() || self.connecting.is_some() || self.tasks.reserved() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        store::set_auto(&aliases::format(id), false)?;
        self.automatic.remove(&aliases::format(id));
        let scanning = self.scan.is_some();
        self.close_scan().await?;
        self.runtime.revoke(id).await.map_err(runtime_error)?;
        if scanning && self.ipc.ready {
            self.start_scan().await?;
        }
        self.aliases.update(&self.aliases_path, id, None)?;
        self.paired(0).await
    }

    fn command(&self, command: Command) -> io::Result<()> {
        self.live
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected)?
            .session
            .command(command)
    }

    fn file_command(&mut self, command: Command) -> io::Result<()> {
        if self.transfer.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let guard = self.power.acquire_transfer(TRANSFER_BUDGET)?;
        self.command(command)?;
        self.last_progress = None;
        self.transfer = Some(guard);
        self.tasks.lease_started = Instant::now();
        Ok(())
    }

    fn reply_offer(&mut self, id: String, accept: bool) -> io::Result<()> {
        if self.pending_offer.as_ref() != Some(&id) {
            return Err(io::ErrorKind::NotFound.into());
        }
        if accept {
            self.file_command(Command::Accept(id))?;
        } else {
            self.command(Command::Reject(id))?;
        }
        self.pending_offer = None;
        Ok(())
    }

    async fn update(&mut self, update: Option<Update>) -> io::Result<()> {
        match update {
            Some(Update::Waiting) => self.event("waiting", json!({})).await,
            Some(Update::Receiving(offer)) => {
                let (_, peer) = self.identity()?;
                if self.transfer.is_none() {
                    self.transfer = Some(self.power.acquire_transfer(TRANSFER_BUDGET)?);
                }
                self.tasks.lease_started = Instant::now();
                self.tasks.progress = 0;
                self.tasks.active = Some(store::Transfer {
                    name: offer.name,
                    peer,
                    size: offer.size,
                    received: true,
                });
                Ok(())
            }
            Some(Update::Offer(offer) | Update::BatchOffer { summary: offer, .. }) => {
                // Core gives its single file slot to this offer. A locally queued send
                // may hold a power guard while its busy response is still pending.
                self.transfer = None;
                self.tasks.sending_draft = false;
                self.tasks.outgoing.clear();
                self.record("failed");
                let (id, peer) = self.identity()?;
                self.tasks.active = Some(store::Transfer {
                    name: offer.name.clone(),
                    peer,
                    size: offer.size,
                    received: true,
                });
                self.pending_offer = Some(offer.id.clone());
                if self.automatic.contains(&id) && self.reply_offer(offer.id.clone(), true).is_ok()
                {
                    return Ok(());
                }
                if !self.ipc.ready {
                    tasks::show_window();
                }
                self.event(
                    "file_offer",
                    json!({"transfer":offer.id,"name":offer.name,"size":offer.size}),
                )
                .await
            }
            Some(Update::Progress { id, bytes, size }) => {
                if bytes < self.tasks.progress {
                    return Ok(());
                }
                self.tasks.progress = bytes;
                if bytes == size
                    || self
                        .last_progress
                        .is_none_or(|at| at.elapsed() >= Duration::from_millis(250))
                {
                    self.last_progress = Some(Instant::now());
                    let name = self.tasks.active.as_ref().map(|t| t.name.as_str());
                    self.event(
                        "file_progress",
                        json!({"transfer":id,"bytes":bytes,"size":size,"name":name}),
                    )
                    .await?;
                }
                Ok(())
            }
            Some(Update::Saved(path)) => {
                self.transfer = None;
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("book");
                if let Some(t) = &mut self.tasks.active {
                    t.name = name.into();
                }
                self.record("saved");
                self.event("file_saved", json!({"name":name})).await
            }
            Some(Update::Published(_)) => unreachable!("Kindle uses filesystem publication"),
            Some(Update::Sent(name)) => {
                self.record("sent");
                if self.tasks.sending_draft {
                    if self.tasks.selected.remove(Path::new(HOME), 0).is_err() {
                        // Never pop the wrong item if the first commit failed.
                        self.tasks.sending_draft = false;
                        self.event("error", json!({"message":"待发列表未能更新"}))
                            .await?;
                    }
                    self.event("draft",json!({"count":self.tasks.selected.items.len(),"revision":self.tasks.selected.revision})).await?;
                }
                if let Some(next) = self.tasks.outgoing.pop_front() {
                    self.last_progress = None;
                    self.tasks.progress = 0;
                    self.event("sending", json!({"count":self.tasks.outgoing.len()+1}))
                        .await?;
                    self.tasks.active = Some(next);
                    return Ok(());
                }
                self.transfer = None;
                self.tasks.sending_draft = false;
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
                if self.transfer.take().is_none() {
                    self.pending_offer = None;
                }
                self.event("file_error", json!({"message":message})).await
            }
            Some(Update::Error(message)) => self.event("error", json!({"message":message})).await,
            Some(Update::Closed) | None => self.disconnect().await,
        }
    }

    async fn cancel(&mut self) -> io::Result<()> {
        if self.tasks.worker.is_some() {
            self.tasks.cancel_worker();
            return Ok(());
        }
        if self.tasks.ready.is_some() {
            if let Some(connecting) = &self.connecting {
                connecting.cancel();
            }
            return self.export_error("已取消发送").await;
        }
        if let Some(connecting) = &self.connecting {
            connecting.cancel();
            return self.event("stage", json!({"name":"cleaning_up"})).await;
        }
        if self.live.is_some() {
            return self.command(Command::Cancel);
        }
        self.disconnect().await
    }

    async fn disconnect(&mut self) -> io::Result<()> {
        self.release_idle = false;
        let direct = self
            .live
            .as_ref()
            .is_some_and(|link| link.network == Network::P2p);
        if let Err(error) = self.close_radio().await {
            // The supervisor reports NotConnected even after a clean teardown
            // caused by loss of the original WLAN. Keep the UI alive only if
            // neither the secondary interface nor its ownership record remains.
            if !direct
                || error.kind() != io::ErrorKind::NotConnected
                || !group_released(
                    Path::new("/sys/class/net/p2p0"),
                    Path::new("/var/run/peer-connection-kindle-group"),
                )
            {
                return Err(error);
            }
            self.error(&error).await?;
        }
        if !self.ipc.ready {
            let _ = self.start_scan().await;
        }
        self.event("idle", json!({})).await
    }

    async fn close_radio(&mut self) -> io::Result<()> {
        self.record("outcome_unknown");
        self.tasks.outgoing.clear();
        self.tasks.sending_draft = false;
        self.tasks.send_after_connect = None;
        self.tasks.clear_export();
        let connector = self.connecting.take();
        if let Some(connector) = &connector {
            connector.cancel();
        }
        let stopped = self.close_scan().await;
        let connecting = if let Some(connector) = connector {
            connector.close().await
        } else {
            Ok(())
        };
        let live = if let Some(link) = self.live.take() {
            link.close().await
        } else {
            Ok(())
        };
        self.transfer = None;
        self.pending_offer = None;
        stopped.and(connecting).and(live)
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
            tokio::time::sleep(TICK).await;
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

    /// Real on-device service and SQLite, with a fresh identity under a
    /// private temporary directory. No radio discovery, enrollment or UI.
    #[test]
    #[ignore]
    fn device_idle_service() {
        use rustix::net;
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        use std::thread;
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
                    let request = |id, op| {
                        let req = json!({"v":1,"gen":0,"id":id,"op":op}).to_string();
                        net::send(&fd, req.as_bytes(), net::SendFlags::empty()).unwrap();
                    };
                    let expect = |what: &str| {
                        let began = Instant::now();
                        let mut buf = [0u8; 512];
                        loop {
                            match net::recv(&fd, &mut buf[..], net::RecvFlags::DONTWAIT) {
                                Ok((n, _)) => {
                                    let packet =
                                        serde_json::from_slice::<Value>(&buf[..n]).unwrap();
                                    assert_eq!(packet["event"], what);
                                    break packet;
                                }
                                Err(rustix::io::Errno::AGAIN)
                                    if began.elapsed() < Duration::from_secs(3) =>
                                {
                                    thread::sleep(Duration::from_millis(10))
                                }
                                other => panic!("missing {what}: {other:?}"),
                            }
                        }
                    };
                    request(1, "hello");
                    expect("hello");
                    expect("idle");
                    assert_eq!(expect("overlay")["enabled"], lap == 1);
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
                        thread::sleep(Duration::from_secs(2));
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
            tokio::time::timeout(Duration::from_secs(13), app.drive())
                .await
                .unwrap()
                .unwrap();
            ui.await.unwrap();
            assert!(app.scan.is_none() && app.transfer.is_none());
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
