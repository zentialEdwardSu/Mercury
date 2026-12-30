#[cfg(target_os = "android")]
use super::android::Transport;
#[cfg(windows)]
use super::desktop::transport::Transport;
use super::{Item, Model, Result, Shared, err};
use mercury_core::{Command, Config, Session, Update};
use peer_platform::bluetooth::RfcommProvider;
use peer_platform::{BleDriver, BleRole, D1Authentication, LocalInterfaceLease};
use peer_runtime::bootstrap::WifiDirectOptions;
use peer_runtime::{
    Carrier, Device, DiscoveryEvent, DiscoverySources, Error, LinkSelection, PathKind, PeerRuntime,
    PeerSdk, SessionPaths,
    bootstrap::{ConnectionRoute, SpakeInvitation},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) fn question(
    ui: &Shared,
    p: Value,
    until: Instant,
    stopped: Option<&dyn Fn() -> bool>,
    foreground_only: bool,
) -> io::Result<String> {
    // A wireless permission callback may temporarily cover the pairing code.
    // Never consume the answer or clear the prompt of a later request.
    let foreground_only = foreground_only || cfg!(target_os = "android");
    let (generation, code, wake) = {
        let mut m = ui.lock().unwrap();
        if m.cancel
            || m.stopping
            || m.installing
            || m.closing
            || (foreground_only && !m.foreground)
            || m.prompt.as_ref().is_some_and(|p| p["kind"] != "code")
        {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let code = m.prompt.take();
        m.ask(p);
        (m.prompt_generation, code, m.wake_blocking.clone())
    };
    while !stopped.is_some_and(|check| check()) {
        let mut m = ui.lock().unwrap();
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero()
            || m.prompt_generation != generation
            || m.cancel
            || m.stopping
            || m.installing
            || (foreground_only && !m.foreground)
        {
            break;
        }
        if let Some(v) = m.response.take() {
            if v == "yes" && m.foreground {
                m.prompt = code;
                m.notify_view();
            }
            return Ok(v);
        }
        if m.prompt.is_none() {
            break;
        }
        // Only the SDK's external stop predicate has no wakeup API.
        let wait = if stopped.is_some() {
            remaining.min(Duration::from_millis(100))
        } else {
            remaining
        };
        drop(wake.wait_timeout(m, wait).unwrap());
    }
    let mut m = ui.lock().unwrap();
    if m.prompt_generation == generation {
        if m.prompt.take().is_some() {
            m.notify_view();
        }
        m.response = None;
    }
    Err(io::ErrorKind::Interrupted.into())
}
fn pairing(
    ui: &Shared,
    role: BleRole,
    until: Instant,
    stop: &dyn Fn() -> bool,
) -> io::Result<SpakeInvitation> {
    let remaining = || until.saturating_duration_since(Instant::now());
    if stop() || !ui.lock().unwrap().foreground {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if role == BleRole::Peripheral {
        let pin = SpakeInvitation::generate(remaining()).map_err(io::Error::other)?;
        let digits =
            std::str::from_utf8(pin.code().map_err(io::Error::other)?).map_err(io::Error::other)?;
        let mut m = ui.lock().unwrap();
        if m.cancel || m.stopping || m.installing || m.closing || !m.foreground {
            return Err(io::ErrorKind::Interrupted.into());
        }
        m.ask(json!({"kind":"code","code":digits,"message":"enter_other"}));
        Ok(pin)
    } else {
        let pin = question(
            ui,
            json!({"kind":"pin","message":"enter_code"}),
            until,
            Some(stop),
            true,
        )?;
        SpakeInvitation::new(&pin, remaining()).map_err(io::Error::other)
    }
}
fn key(d: &Device) -> String {
    match d.authentication() {
        D1Authentication::Resume(pin) => hex::encode(pin),
        _ => format!(
            "{:04x}-{}-{}",
            d.short_code().unwrap_or_default(),
            d.id().0,
            d.id().1
        ),
    }
}
const RECENT: Duration = Duration::from_secs(9);

// Discovery names are display metadata only. Callers must already have a pinned ID.
fn remember_name<'a>(
    m: &mut Model,
    id: &str,
    advertised: Option<&'a str>,
    lan: bool,
) -> Option<&'a str> {
    let name = advertised.filter(|name| super::valid(name))?;
    if let Some(pref) = m.preferences.get(id) {
        if pref.broadcast == name {
            return Some(name);
        }
        // A BLE advertisement may only have room for the start of the LAN name.
        if !lan && pref.broadcast.starts_with(name) {
            return None;
        }
    }
    if let Err(error) = m.update_pref(id, |pref| pref.broadcast = name.into()) {
        m.journal
            .capture(super::Code::PeerNameSaveFailed, "devices.broadcast", &error);
    }
    Some(name)
}

pub(super) fn rows(
    m: &mut Model,
    runtime: &PeerRuntime,
    observed: &BTreeMap<(u64, u64), Device>,
) -> Option<Instant> {
    let recovered = !observed.is_empty() && m.error.as_deref() == Some("restoring_discovery");
    if recovered {
        m.error = None;
    }
    let mut peers = BTreeMap::new();
    let now = Instant::now();
    let mut expiry = BTreeMap::new();
    for (pin, _) in runtime.paired_peers() {
        let id = hex::encode(pin);
        let pending = m.forget.pending(pin);
        let pref = m.preferences.get(&id).cloned().unwrap_or_default();
        let kindle = pref.platform == "kindle";
        let name = if pref.broadcast.is_empty() {
            pref.platform
        } else {
            pref.broadcast
        };
        if let Some(until) = m
            .last_seen
            .get(&id)
            .map(|at| *at + RECENT)
            .filter(|t| *t > now)
        {
            expiry.insert(id.clone(), until);
        }
        peers.insert(
            id.clone(),
            json!({"id":id,"name":name,"kindle":kindle,"paired":true,"online":expiry.contains_key(&id),"auto":pref.automatic && !pending,"forgetPending":pending}),
        );
    }
    // Temporary sessions intentionally do not pin the peer. Fresh discovery
    // rounds can still advertise it as unpaired. Hide that duplicate only
    // when its per-round hint matches, never just because the names match.
    let temporary: Vec<peer_runtime::PeerId> = m
        .live
        .iter()
        .filter(|(_, live)| live.temporary && !live.end)
        .filter_map(|(id, _)| hex::decode(id).ok()?.try_into().ok())
        .collect();
    for d in observed.values() {
        if matches!(d.authentication(), D1Authentication::Pair)
            && temporary.iter().any(|&peer| d.advertises_peer(peer))
        {
            continue;
        }
        let id = key(d);
        if let D1Authentication::Resume(pin) = d.authentication()
            && let Some(peer) = peers.get_mut(&id)
        {
            expiry.remove(&id);
            m.last_seen.insert(id.clone(), now);
            peer["online"] = true.into();
            if !m.forget.pending(pin)
                && let Some(name) = remember_name(m, &id, d.display_name(), d.has_lan())
            {
                peer["name"] = name.into();
            }
        } else if m.foreground && matches!(d.authentication(), D1Authentication::Pair) {
            let name = d
                .display_name()
                .filter(|name| super::valid(name))
                .unwrap_or_default();
            peers.insert(
                id.clone(),
                json!({"id":id,"name":name,"online":true,"paired":false,"auto":false,"forgetPending":false}),
            );
        }
    }
    m.lan_peers = observed.values().filter(|d| d.has_lan()).map(key).collect();
    for (id, live) in &m.live {
        if live.end {
            continue;
        }
        let row = peers.entry(id.clone()).or_insert_with(
            || json!({"id":id,"name":live.name,"paired":false,"auto":false,"forgetPending":false}),
        );
        row["temporary"] = live.temporary.into();
        if live.temporary {
            row["auto"] = false.into();
        }
        row["online"] = true.into();
        row["route"] = super::route_label(live.route).into();
        row["carrier"] = super::carrier_label(live.carrier).into();
        let upgrades = super::upgrade_views(live);
        if !upgrades.is_empty() {
            row["upgradeCandidates"] = upgrades.into();
        }
    }
    let peers: Vec<_> = peers.into_values().collect();
    if recovered || m.peers != peers {
        m.peers = peers;
        m.notify_view();
    }
    expiry.into_values().min()
}

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

async fn cancelled(ui: &Shared, pairing: bool) {
    let mut changed = ui.lock().unwrap().changed.subscribe();
    loop {
        {
            let m = ui.lock().unwrap();
            if m.cancel || m.stopping || m.installing || (pairing && !m.foreground) {
                return;
            }
        }
        if changed.changed().await.is_err() {
            return;
        }
    }
}
pub(super) struct Reconnect {
    id: String,
    retry: mercury_core::Retry,
    files: Vec<Item>,
    pub(super) attempts: u8,
    pub(super) manual: bool,
    total: usize,
}

#[path = "worker/connection.rs"]
mod connection;
#[path = "worker/lifecycle.rs"]
mod lifecycle;
#[path = "worker/parallel.rs"]
mod parallel;
#[path = "worker/route.rs"]
pub(super) mod route;

pub(super) fn run(ui: Shared, runtime: PeerRuntime, transport: Transport) {
    lifecycle::run(&ui, &runtime, &transport);
}

pub(super) struct Inbox {
    pub staging: std::path::PathBuf,
    pub disrupted: bool,
    pub destination: Option<Arc<dyn mercury_core::ReceiveDestination>>,
}
pub(super) struct Round<'a> {
    pub paths: route::Paths,
    #[cfg(target_os = "android")]
    pub app: &'a tauri::AppHandle,
    pub ui: &'a Shared,
    pub runtime: &'a PeerRuntime,
    pub foreground: bool,
    pub(super) name: String,
    pub established: bool,
    pub cleanup_ok: bool,
    pub handoff: Option<parallel::Handoff>,
    pub has_rfcomm: bool,
    pub ble_unavailable: Arc<AtomicBool>,
    pub session_paths: Option<SessionPaths>,
}
impl Round<'_> {
    pub fn sdk<B: BleDriver + 'static>(
        &mut self,
        lan: Option<(Arc<dyn LocalInterfaceLease>, u8)>,
        direct: Option<WifiDirectOptions>,
        ble: Option<impl Fn() -> io::Result<Arc<B>> + Send + Sync + 'static>,
        rfcomm: Option<Arc<dyn RfcommProvider>>,
    ) -> Result<(PeerSdk, DiscoverySources)> {
        let runtime = self.runtime;
        let retrying = self
            .ui
            .lock()
            .unwrap()
            .reconnect
            .as_ref()
            .is_some_and(|r| !r.manual);
        let (direct, ble, rfcomm) = if retrying {
            (None, None, None)
        } else {
            (direct, ble, rfcomm)
        };
        let has_rfcomm = rfcomm.is_some();
        self.has_rfcomm = has_rfcomm;
        self.ble_unavailable.store(false, Ordering::Release);
        let sources = DiscoverySources {
            udp: lan.is_some(),
            ble: ble.is_some(),
            // Enable Classic Inquiry/SDP only when no BLE adapter is available.
            classic: ble.is_none() && has_rfcomm,
        };
        self.paths.lan = lan.as_ref().map(|(lease, _)| lease.loss().clone());
        let direct = direct.map(|options| self.paths.track(options, self.ui));
        let mut base_paths = SessionPaths::default();
        if let Some(provider) = &rfcomm {
            base_paths = base_paths.with_bluetooth(
                provider.clone(),
                provider.pairing_mode().default_service(),
                None,
            );
        }
        let mut fallbacks = vec![LinkSelection::new(PathKind::Lan)];
        if has_rfcomm {
            fallbacks.push(LinkSelection::exact(PathKind::Bluetooth, Carrier::Rfcomm));
        }
        base_paths = base_paths.with_fallbacks(fallbacks);
        self.session_paths = Some(base_paths.clone());
        let initial_paths = if let Some((lease, prefix)) = &lan {
            base_paths.with_picker_lan(lease.clone(), *prefix)
        } else {
            base_paths
        };
        let session_runtime = runtime.clone().with_session_paths(initial_paths);
        let mut sdk = match (lan, direct, rfcomm) {
            (Some((lease, prefix)), direct, rfcomm) => {
                let mut sdk = PeerSdk::lan(session_runtime, lease, prefix);
                if let Some(d) = direct
                    && sources.ble
                {
                    sdk = sdk.with_wifi_direct(d);
                }
                if let Some(provider) = rfcomm {
                    sdk = sdk.with_rfcomm(provider);
                }
                sdk
            }
            (None, Some(d), rfcomm) if sources.ble => {
                let mut sdk =
                    PeerSdk::with_optional_ble(session_runtime, ConnectionRoute::WifiDirect(d));
                if let Some(provider) = rfcomm {
                    sdk = sdk.with_rfcomm(provider);
                }
                sdk
            }
            (None, _, Some(provider)) => PeerSdk::bluetooth_first(session_runtime, provider),
            _ => return Err("no_network".into()),
        }
        .with_device_name(&self.name)
        .map_err(err)?
        .with_foreground(self.foreground)
        .with_timeout(Duration::from_secs(if retrying { 15 } else { 75 }));
        if let Some(open) = ble {
            sdk = sdk.with_ble_factory(move || Ok(open()?));
        }
        let status_ui = self.ui.clone();
        let ble_unavailable = self.ble_unavailable.clone();
        let sdk = sdk.with_discovery_status(move |source, available, reason| {
            let mut m = status_ui.lock().unwrap();
            let code = if available {
                super::Code::SourceReady
            } else {
                super::Code::SourceUnavailable
            };
            let foreground = m.foreground;
            m.journal.detail(
                code,
                format!("transport={source} foreground={foreground} {reason}"),
            );
            if source == "ble" && !available && has_rfcomm {
                ble_unavailable.store(true, Ordering::Release);
                m.wake();
            }
        });
        let pairing_ui = self.ui.clone();
        let temporary_ui = self.ui.clone();
        let sdk = sdk.with_temporary_confirmation(move |role, _, until, stop| {
            // Initiating an invitation is consent for exactly the selected
            // discovery row. A remote invitation always needs its own decision.
            let (initiated, name) = {
                let m = temporary_ui.lock().unwrap();
                if !m.invite || !m.foreground || !m.can_cancel() {
                    return Ok(false);
                }
                (m.initiated, m.invite_name.clone())
            };
            if role == BleRole::Central {
                return Ok(initiated && !stop() && Instant::now() < until);
            }
            if initiated {
                return Ok(false);
            }
            question(
                &temporary_ui,
                json!({"kind":"invite","peer":name}),
                until,
                Some(stop),
                true,
            )
            .map(|v| v == "yes")
        });
        Ok((
            sdk.with_pairing(move |role, until, stop| pairing(&pairing_ui, role, until, stop)),
            sources,
        ))
    }
    pub async fn serve(
        &mut self,
        sdk: PeerSdk,
        sources: DiscoverySources,
        inbox: impl FnOnce() -> Result<Inbox>,
    ) -> Result<()> {
        connection::serve(self, sdk, sources, inbox).await
    }
}

struct Preflight {
    files: Vec<Item>,
    kindle: bool,
    job: mercury_core::PreparingBatch,
}

impl Preflight {
    fn start(m: &Model, id: &str) -> Self {
        let files = m
            .reconnect
            .as_ref()
            .map_or_else(
                || {
                    if m.selection.is_empty() {
                        &m.draft.files
                    } else {
                        &m.selection
                    }
                },
                |r| &r.files,
            )
            .clone();
        // The cached platform is only a hint for speculative local work.
        let kindle = m
            .preferences
            .get(id)
            .is_some_and(|p| p.platform == "kindle");
        let job = mercury_core::PreparingBatch::named(
            files
                .iter()
                .map(|i| (i.path.clone(), i.name.clone()))
                .collect(),
            kindle,
        );
        Self { files, kindle, job }
    }
}

fn outgoing_batch(peer: &str, count: usize, size: u64) -> Value {
    // The exchange FSM supplies the phase for both preparation and approval.
    json!({"name":format!("/batch/{count}"),"bytes":0,"size":size,
        "peer":peer,"index":null,"count":count,"incoming":false})
}

fn preparing_batch(peer: &str, files: &[Item]) -> Result<Value> {
    let size = files
        .iter()
        .try_fold(0u64, |n, file| n.checked_add(file.size))
        .ok_or("too_large")?;
    let mut a = outgoing_batch(peer, files.len(), size);
    a["name"] = files[0].display_name().into();
    Ok(a)
}

fn start(
    m: &mut Model,
    s: &Session,
    peer: &str,
    prepared: Option<Preflight>,
) -> Result<(Vec<Item>, usize)> {
    if m.current.expired() {
        return Err("no_resume".into());
    }
    m.expires = None;
    let (files, retry, count) = match m.reconnect.take() {
        Some(reconnect) => (reconnect.files, Some(reconnect.retry), reconnect.total),
        None => {
            let files = prepared.as_ref().map_or_else(
                || {
                    if m.selection.is_empty() {
                        &m.draft.files
                    } else {
                        &m.selection
                    }
                },
                |p| &p.files,
            );
            if !files
                .iter()
                .all(|item| m.draft.files.contains(item) || m.selection.contains(item))
            {
                return Err("list_expired".into());
            }
            (files.clone(), None, files.len())
        }
    };
    if files.is_empty() {
        return Err("select_files".into());
    }
    if let Some(item) = files.iter().find(|i| i.missing()) {
        return Err(format!("reselect:{}", item.name));
    }
    if s.remote() == "kindle" {
        for item in &files {
            if item.size == 0
                || item.size > mercury_core::book::KINDLE_LIMIT
                || mercury_core::book::kind(&item.name).is_err()
            {
                return Err(format!("kindle_rejected:{}", item.name));
            }
        }
    }
    m.busy = true;
    if m.total == 0 {
        m.total = count;
        m.size = files.iter().map(|i| i.size).sum();
    }
    // A resume requests only its first item. A fresh manifest prepares all
    // items concurrently and has no current file until the batch is approved.
    m.active = Some(if retry.is_none() && files.len() > 1 {
        preparing_batch(peer, &files)?
    } else {
        json!({"name":files[0].display_name(),"size":files[0].size,"bytes":0,"peer":peer,"incoming":false,"index":count-files.len()+1,"count":count})
    });
    let prepared = prepared.filter(|p| p.kindle == (s.remote() == "kindle") && p.files == files);
    s.command(if let Some(p) = prepared {
        Command::Preparing(p.job, retry)
    } else {
        let items = files
            .iter()
            .map(|i| (i.path.clone(), i.name.clone()))
            .collect();
        Command::Preparing(
            mercury_core::PreparingBatch::named(items, s.remote() == "kindle"),
            retry,
        )
    })
    .map_err(err)?;
    Ok((files, count))
}

fn preview(names: &[String]) -> String {
    let mut sample = names[..names.len().min(4)].join("\n");
    if names.len() > 4 {
        sample.push_str("\n…")
    }
    sample
}

enum Intent {
    Send(Preflight),
    Receive,
    Idle,
}

#[path = "worker/exchange.rs"]
mod exchange;
use exchange::run as exchange;

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
