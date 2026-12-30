use super::{
    Config, D1Authentication, Device, DiscoveryEvent, DiscoverySources, Duration, Error, Inbox,
    Instant, Intent, LinkSelection, PeerSdk, Preflight, Result, Round, Session, cancelled, err,
    exchange, json, key, question, remember_name, rows, wait_until,
};
use crate::host::Code;
use peer_runtime::{Carrier, Connection, Discovery, PathKind};
use statig::prelude::*;
use std::{collections::BTreeMap, sync::atomic::Ordering};

enum Event {
    DiscoveryOpened,
    DiscoveryChanged,
    Selected { confirm_pairing: bool },
    PairingApproved,
    Linked,
    IdentityVerified,
    SessionOpened,
    Ready,
    Finished(Result<()>),
    Closed(Result<()>),
}

struct SessionFlow;

#[state_machine(initial = "State::opening_discovery()")]
impl SessionFlow {
    #[state(superstate = "active")]
    fn opening_discovery(event: &Event) -> Outcome<State> {
        match event {
            Event::DiscoveryOpened => Transition(State::discovering()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn discovering(event: &Event) -> Outcome<State> {
        match event {
            Event::DiscoveryChanged => Handled,
            Event::Selected {
                confirm_pairing: true,
            } => Transition(State::confirming_pairing()),
            Event::Selected {
                confirm_pairing: false,
            } => Transition(State::connecting()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn confirming_pairing(event: &Event) -> Outcome<State> {
        match event {
            Event::PairingApproved => Transition(State::connecting()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn connecting(event: &Event) -> Outcome<State> {
        match event {
            Event::Linked => Transition(State::verifying_identity()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn verifying_identity(event: &Event) -> Outcome<State> {
        match event {
            Event::IdentityVerified => Transition(State::opening_session()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn opening_session(event: &Event) -> Outcome<State> {
        match event {
            Event::SessionOpened => Transition(State::ready()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn ready(event: &Event) -> Outcome<State> {
        match event {
            Event::Ready => Transition(State::exchanging()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn exchanging() -> Outcome<State> {
        Super
    }

    #[superstate]
    fn active(event: &Event) -> Outcome<State> {
        match event {
            Event::Finished(result) => Transition(State::closing(result.clone())),
            _ => Handled,
        }
    }

    #[state(local_storage("result: Result<()>"))]
    fn closing(event: &Event) -> Outcome<State> {
        match event {
            Event::Closed(Ok(())) => Transition(State::closed()),
            Event::Closed(Err(error)) => Transition(State::failed(error.clone())),
            _ => Handled,
        }
    }

    #[state]
    fn closed() -> Outcome<State> {
        Handled
    }

    #[state(local_storage("error: String"))]
    fn failed() -> Outcome<State> {
        Handled
    }
}

struct Selected {
    device: Device,
    link: LinkSelection,
    sending: bool,
}

/// Prefer faster IP media first and fall back to Classic Bluetooth RFCOMM
/// only when neither LAN nor Wi-Fi Direct is available.
fn select_link(device: &Device, incoming: bool, temporary: bool) -> Option<LinkSelection> {
    let links = if incoming {
        device.incoming_links()
    } else {
        device.links()
    };
    let pick = |path: PathKind| {
        links.iter().find(|l| l.path == path).map(|l| {
            if path == PathKind::Bluetooth {
                LinkSelection::exact(PathKind::Bluetooth, Carrier::Rfcomm)
            } else {
                LinkSelection::new(l.path)
            }
        })
    };
    if temporary {
        return pick(PathKind::Lan).or_else(|| pick(PathKind::DirectWifi));
    }
    pick(PathKind::Lan)
        .or_else(|| pick(PathKind::DirectWifi))
        .or_else(|| pick(PathKind::Bluetooth))
}

struct Ready {
    id: String,
    peer: String,
    intent: Intent,
}

pub(super) async fn serve(
    round: &mut Round<'_>,
    mut sdk: PeerSdk,
    mut sources: DiscoverySources,
    inbox: impl FnOnce() -> Result<Inbox>,
) -> Result<()> {
    let mut machine = SessionFlow.state_machine();
    let mut observed = Observed {
        started: Some(Instant::now()),
        ..Default::default()
    };
    let mut changed = round.ui.lock().unwrap().changed.subscribe();
    let mut picker = None;
    let mut selected = None;
    let mut preflight = None;
    let mut link = None;
    let mut monitors = tokio::task::JoinSet::new();
    let mut session = None;
    let mut ready = None;
    let mut inbox = Some(inbox);
    loop {
        let event = match machine.state() {
            State::OpeningDiscovery {} => match sdk.discover_with_sources(sources).await {
                Ok(discovery) => {
                    picker = Some(discovery);
                    Event::DiscoveryOpened
                }
                Err(error) => discovery_failed(round, error),
            },
            State::Discovering {} => {
                if round.has_rfcomm
                    && !sources.classic
                    && round.ble_unavailable.load(Ordering::Acquire)
                {
                    sources.classic = true;
                    if let Some(discovery) = picker.as_mut() {
                        let _ = discovery.set_sources(sources).await;
                    }
                }
                observed
                    .step(
                        round,
                        picker.as_mut().expect("open discovery"),
                        &mut changed,
                        &mut selected,
                    )
                    .await
            }
            State::ConfirmingPairing {} => {
                confirm_pairing(round, &selected.as_ref().expect("selected device").device).await
            }
            State::Connecting {} => {
                let selection = selected.as_ref().expect("selected device");
                let discovery = picker.take().expect("open discovery");
                match connect(round, discovery, selection, &mut preflight).await {
                    Ok(Some(connected)) => {
                        round.watch_route(&connected, &mut monitors);
                        round.established = true;
                        link = Some(connected);
                        Event::Linked
                    }
                    Ok(None) => Event::Finished(Ok(())),
                    Err(error) => Event::Finished(Err(error)),
                }
            }
            State::VerifyingIdentity {} => verify_identity(
                round,
                &selected.as_ref().expect("selected device").device,
                link.as_ref().expect("open link"),
            ),
            State::OpeningSession {} => match open_session(
                round,
                &selected.as_ref().expect("selected device").device,
                link.as_ref().expect("verified link"),
                inbox.take().expect("unused inbox"),
            )
            .await
            {
                Ok(Some(opened)) => {
                    session = Some(opened);
                    Event::SessionOpened
                }
                Ok(None) => Event::Finished(Ok(())),
                Err(error) => Event::Finished(Err(error)),
            },
            State::Ready {} => match ready_session(
                round,
                &selected.as_ref().expect("selected device").device,
                link.as_ref().expect("verified link"),
                session.as_ref().expect("open session"),
                preflight.take(),
            ) {
                Ok(details) => {
                    ready = Some(details);
                    Event::Ready
                }
                Err(error) => Event::Finished(Err(error)),
            },
            State::Exchanging {} => {
                let Ready { id, peer, intent } = ready.take().expect("ready session");
                #[cfg(all(test, windows))]
                {
                    round.ui.lock().unwrap().probe_lan = link
                        .as_ref()
                        .filter(|link| link.info().path == PathKind::Lan)
                        .map(|link| link.peer().clone());
                }
                if let Some(incoming) = session.as_mut().unwrap().take_receiver() {
                    // A completed permanent pairing has no file operation. Do
                    // not offer its closing socket to a newly selected batch.
                    if matches!(&intent, Intent::Idle) && !session.as_ref().unwrap().temporary() {
                        incoming.shutdown().await;
                        machine.handle(&Event::Finished(Ok(())));
                        continue;
                    }
                    round.handoff = Some(super::parallel::Handoff {
                        id,
                        name: peer,
                        link: link.take().unwrap(),
                        outgoing: session.take().unwrap(),
                        incoming,
                        intent,
                        monitors: std::mem::take(&mut monitors),
                        base_paths: round.session_paths.clone(),
                    });
                    machine.handle(&Event::Finished(Ok(())));
                    continue;
                }
                let result = exchange(
                    round.ui,
                    &id,
                    &peer,
                    session.as_mut().expect("open session"),
                    intent,
                )
                .await;
                round
                    .ui
                    .lock()
                    .unwrap()
                    .last_seen
                    .insert(id, Instant::now());
                Event::Finished(result)
            }
            State::Closing { result } => {
                monitors.shutdown().await;
                #[cfg(all(test, windows))]
                if round.established && round.handoff.is_none() {
                    round.ui.lock().unwrap().probe_lan.take();
                }
                if round.handoff.is_none() {
                    round.ui.lock().unwrap().close_operation();
                }
                drop(picker.take());
                drop(preflight.take());
                if let Some(session) = session.take() {
                    session.shutdown().await;
                }
                let link_result = match link.take() {
                    Some(link) => link.shutdown().await,
                    None => Ok(()),
                };
                let discovery_result = sdk.stop_discovery().await;
                if let Err(e) = &link_result {
                    round.ui.lock().unwrap().journal.capture(
                        Code::CleanupFailed,
                        "Connection::shutdown",
                        e,
                    );
                }
                if let Err(e) = &discovery_result {
                    round.ui.lock().unwrap().journal.capture(
                        Code::CleanupFailed,
                        "PeerSdk::stop_discovery",
                        e,
                    );
                }
                round.cleanup_ok = link_result.is_ok() && discovery_result.is_ok();
                Event::Closed(discovery_result.map_err(err).and_then(|()| {
                    link_result
                        .map_err(|_| "check_network".into())
                        .and(result.clone())
                }))
            }
            State::Closed {} => return Ok(()),
            State::Failed { error } => return Err(error.clone()),
        };
        machine.handle(&event);
    }
}

#[derive(Default)]
struct Observed {
    started: Option<Instant>,
    seen: std::collections::BTreeSet<((u64, u64), u8)>,
    devices: BTreeMap<(u64, u64), Device>,
    aliases: BTreeMap<String, (u64, u64)>,
    request_until: Option<Instant>,
}

impl Observed {
    async fn step(
        &mut self,
        round: &Round<'_>,
        picker: &mut Discovery,
        changed: &mut tokio::sync::watch::Receiver<()>,
        selected: &mut Option<Selected>,
    ) -> Event {
        let offline_at = {
            let mut m = round.ui.lock().unwrap();
            let offline_at = rows(&mut m, round.runtime, &self.devices);
            m.retire_expired();
            m.schedule();
            let queued = m
                .queue
                .iter()
                .flat_map(|op| [op.expires, op.ready])
                .flatten()
                .filter(|at| *at > Instant::now())
                .min();
            let offline_at = offline_at
                .into_iter()
                .chain(queued)
                .chain(m.current.expires)
                .min();
            // Closing to the tray can restart discovery while a send is queued.
            if m.cancel
                || m.stopping
                || m.installing
                || (m.restart && !matches!(m.request, Some((_, true))))
            {
                return Event::Finished(Ok(()));
            }
            if let Some((id, sending)) = &m.request {
                if let Some(device) = self
                    .devices
                    .values()
                    .find(|d| key(d) == *id)
                    .or_else(|| self.aliases.get(id).and_then(|row| self.devices.get(row)))
                    .copied()
                    && let Some(chosen) = select_link(&device, false, m.invite)
                {
                    if chosen.path == PathKind::DirectWifi && m.conflicts() {
                        m.defer_direct();
                        self.request_until = None;
                        return Event::DiscoveryChanged;
                    }
                    let original_route = m.reconnect.as_ref().is_none_or(|retry| {
                        *sending
                            && retry.id == *id
                            && (chosen.path == PathKind::Lan || retry.manual)
                    });
                    if (!m.invite
                        && *sending
                            != matches!(device.authentication(), D1Authentication::Resume(_)))
                        || (*sending && key(&device) != *id)
                        || !original_route
                    {
                        return Event::Finished(Err("reselect_device".into()));
                    }
                    *selected = Some(Selected {
                        device,
                        link: chosen,
                        sending: *sending,
                    });
                    m.initiated = true;
                    m.request.take();
                    m.set_stage("connecting");
                    return Event::Selected {
                        confirm_pairing: false,
                    };
                }
                let now = Instant::now();
                if (!sending && !m.invite)
                    || now
                        >= *self
                            .request_until
                            .get_or_insert(now + Duration::from_secs(8))
                {
                    return Event::Finished(Err("device_offline".into()));
                }
            } else if m.reconnect.is_none()
                && let Some((device, chosen)) = self.devices.values().find_map(|device| {
                    if !device.incoming()
                        || m.live.contains_key(&key(device))
                        || !matches!(
                            device.authentication(),
                            D1Authentication::Resume(_) | D1Authentication::Pair
                        )
                    {
                        return None;
                    }
                    let chosen = select_link(device, true, device.temporary_invitation())?;
                    if chosen.path == PathKind::DirectWifi && m.conflicts() {
                        return None;
                    }
                    Some((*device, chosen))
                })
            {
                let confirm_pairing = !device.temporary_invitation()
                    && matches!(device.authentication(), D1Authentication::Pair);
                if confirm_pairing && (!round.foreground || !m.foreground) {
                    return Event::Finished(Ok(()));
                }
                *selected = Some(Selected {
                    device,
                    link: chosen,
                    sending: false,
                });
                m.begin_operation();
                m.target = key(&device);
                m.invite = device.temporary_invitation();
                m.initiated = false;
                m.journal.note(Code::Incoming);
                m.stage = if confirm_pairing {
                    "pair_wait"
                } else {
                    "connecting"
                };
                m.notify_view();
                return Event::Selected { confirm_pairing };
            } else if m.reconnect.is_none()
                && round.foreground
                && m.foreground
                && let Some((device, chosen)) = self.devices.values().find_map(|device| {
                    let D1Authentication::Resume(pin) = device.authentication() else {
                        return None;
                    };
                    if !round.runtime.is_pinned(pin) || !m.forget.claim(pin) {
                        return None;
                    }
                    let chosen = select_link(device, false, false)?;
                    Some((*device, chosen))
                })
            {
                *selected = Some(Selected {
                    device,
                    link: chosen,
                    sending: false,
                });
                m.begin_operation();
                m.set_stage("unpairing");
                return Event::Selected {
                    confirm_pairing: false,
                };
            }
            offline_at
        };
        let deadline = self.request_until.into_iter().chain(offline_at).min();
        let event = tokio::select! {
            _ = changed.changed() => return Event::DiscoveryChanged,
            _ = wait_until(deadline) => return Event::DiscoveryChanged,
            event = picker.next_event() => match event {
                Ok(event) => event,
                Err(Error::Timeout) if self.request_until.is_some() => {
                    return Event::Finished(Err("device_offline".into()));
                }
                Err(Error::Timeout) => return Event::Finished(Ok(())),
                Err(error) => return discovery_failed(round, error),
            }
        };
        match event {
            DiscoveryEvent::Upsert(device) => {
                for (enabled, kind, code) in [
                    (device.has_lan(), 0u8, Code::LanCandidate),
                    (device.has_ble(), 1u8, Code::BleCandidate),
                    (device.has_classic(), 2u8, Code::ClassicCandidate),
                ] {
                    if enabled && self.seen.insert((device.id(), kind)) {
                        let elapsed = self.started.map_or(0, |start| start.elapsed().as_millis());
                        let paired = matches!(device.authentication(), D1Authentication::Resume(_));
                        round.ui.lock().unwrap().journal.detail(code,format!(
                            "platform={} firstMs={elapsed} incoming={} paired={paired} foreground={}",
                            std::env::consts::OS,device.incoming(),round.foreground));
                    }
                }
                self.devices.insert(device.id(), device);
            }
            DiscoveryEvent::Removed(row) => {
                if let Some(device) = self.devices.remove(&row)
                    && let D1Authentication::Resume(pin) = device.authentication()
                {
                    round
                        .ui
                        .lock()
                        .unwrap()
                        .last_seen
                        .insert(hex::encode(pin), Instant::now());
                }
            }
            DiscoveryEvent::Merged { from, into } => {
                if let Some(device) = self.devices.remove(&from) {
                    self.aliases.insert(key(&device), into);
                }
                for row in self.aliases.values_mut() {
                    if *row == from {
                        *row = into;
                    }
                }
            }
        }
        Event::DiscoveryChanged
    }
}

fn discovery_failed(round: &Round<'_>, error: Error) -> Event {
    let mut m = round.ui.lock().unwrap();
    // Background discovery without an active task can restart several times a second.
    if m.can_cancel() {
        m.journal
            .capture(Code::DiscoveryFailed, "PeerSdk::discovery", &error);
    }
    Event::Finished(Err(err(error)))
}

async fn confirm_pairing(round: &Round<'_>, device: &Device) -> Event {
    let message = device
        .display_name()
        .filter(|name| crate::host::valid(name))
        .map_or_else(
            || "pair_nearby".to_owned(),
            |name| format!("pair_with:{name}"),
        );
    let prompt = json!({"kind":"confirm","message":message});
    let model = round.ui.clone();
    let answer = tokio::task::spawn_blocking(move || {
        question(
            &model,
            prompt,
            Instant::now() + Duration::from_secs(45),
            None,
            true,
        )
    })
    .await;
    match answer {
        Ok(Ok(value)) if value == "yes" => Event::PairingApproved,
        Ok(Ok(_)) => Event::Finished(Ok(())),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::Interrupted => {
            Event::Finished(Ok(()))
        }
        Ok(Err(error)) => Event::Finished(Err(err(error))),
        Err(error) => Event::Finished(Err(err(error))),
    }
}

async fn connect(
    round: &Round<'_>,
    picker: Discovery,
    selected: &Selected,
    preflight: &mut Option<Preflight>,
) -> Result<Option<Connection>> {
    let Selected {
        device,
        link: target,
        sending,
    } = *selected;
    {
        let mut m = round.ui.lock().unwrap();
        if m.cancel || m.stopping || m.installing {
            return Ok(None);
        }
        if matches!(device.authentication(), D1Authentication::Resume(pin) if m.forget.pending(pin))
        {
            m.set_stage("unpairing");
        } else {
            m.set_stage("connecting");
        }
        #[cfg(target_os = "android")]
        {
            m.wifi_issue = None;
        }
        m.invite_name = device
            .display_name()
            .filter(|name| crate::host::valid(name))
            .unwrap_or_default()
            .into();
        if m.invite {
            m.set_stage("inviting");
        }
        let foreground = m.foreground;
        m.journal.detail(
            Code::Dial,
            format!(
                "lan={} ble={} incoming={} pairing={} foreground={}",
                device.has_lan(),
                device.has_ble(),
                device.incoming(),
                matches!(device.authentication(), D1Authentication::Pair),
                foreground
            ),
        );
        *preflight = sending.then(|| Preflight::start(&m, &key(&device)));
    }
    #[cfg(test)]
    eprintln!("selected lan={} ble={}", device.has_lan(), device.has_ble());
    let pairing = matches!(device.authentication(), D1Authentication::Pair);
    tokio::select! {
        biased;
        _ = cancelled(round.ui, pairing) => Ok(None),
        link = async {
            let ephemeral=pairing && round.ui.lock().unwrap().invite;
            if ephemeral {
                picker.connect_temporary_via(device, target).await
            } else {
                picker.connect_via(device, target).await
            }
        } => link.map(Some).map_err(|error| {
            #[cfg(windows)]
            let issue = (target.path == PathKind::DirectWifi)
                .then(|| round.paths.direct_adapter.get().and_then(|a| a.connection_issue(&error)))
                .flatten();
            let mut m = round.ui.lock().unwrap();
            m.journal.capture(Code::SdkFailure, "Discovery::connect_via", &error);
            if error.is_store_in_use() {
                return "store_in_use".into();
            }
            #[cfg(windows)]
            if let Some(issue) = issue {
                m.journal.detail(Code::DirectCheckFailed, issue.into());
                return issue.into();
            }
            #[cfg(target_os = "android")]
            if let Some(issue) = m.wifi_issue.take() {
                return format!("{issue}:{error}");
            }
            format!("connect_failed:{error}")
        }),
    }
}

fn verify_identity(round: &Round<'_>, device: &Device, link: &Connection) -> Event {
    #[cfg(test)]
    eprintln!("path={:?}", link.info().path);
    let mut m = round.ui.lock().unwrap();
    match link.info().path {
        PathKind::Lan => m.journal.note(Code::Lan),
        PathKind::DirectWifi => m.journal.note(Code::Direct),
        PathKind::Bluetooth => m.journal.note(Code::Bluetooth),
        _ => {}
    }
    m.set_stage("verifying_device");
    let pin = link.info().peer_id;
    let ephemeral = m.invite && matches!(device.authentication(), D1Authentication::Pair);
    if matches!(device.authentication(), D1Authentication::Resume(expected) if expected != pin)
        || (!ephemeral && !round.runtime.is_pinned(pin))
        || m.live.contains_key(&hex::encode(pin))
        || m.reconnect.as_ref().is_some_and(|retry| {
            retry.id != hex::encode(pin) || (!retry.manual && link.info().path != PathKind::Lan)
        })
    {
        return Event::Finished(Err("identity_changed".into()));
    }
    // Pairing commits the SDK pin before the application session can open.
    if !ephemeral && !m.forget.pending(pin) {
        remember_name(
            &mut m,
            &hex::encode(pin),
            device.display_name(),
            device.has_lan(),
        );
    }
    if m.prompt.take().is_some() {
        m.notify_view();
    }
    if m.cancel || m.stopping || m.installing {
        return Event::Finished(Ok(()));
    }
    m.journal.note(
        if !ephemeral && matches!(device.authentication(), D1Authentication::Pair) {
            Code::Paired
        } else {
            Code::Verified
        },
    );
    Event::IdentityVerified
}

async fn open_session(
    round: &Round<'_>,
    device: &Device,
    link: &Connection,
    inbox: impl FnOnce() -> Result<Inbox>,
) -> Result<Option<Session>> {
    let inbox = inbox()?;
    let config = Config {
        platform: std::env::consts::OS.into(),
        network: "auto".into(),
        central: link.info().role == peer_platform::BleRole::Central,
        nonce: [0; 4],
        remote: None,
        inbox: inbox.staging,
        kindle: false,
        disrupted: inbox.disrupted,
    };
    let peer = link.peer().clone();
    let (queue, recovery, invite) = {
        let m = round.ui.lock().unwrap();
        (m.forget.clone(), m.recovery.clone(), m.invite)
    };
    let pairing = matches!(device.authentication(), D1Authentication::Pair);
    let ui = round.ui.clone();
    let name = device
        .display_name()
        .filter(|name| crate::host::valid(name))
        .unwrap_or_default()
        .to_string();
    let mode = mercury_core::ClientMode {
        invite,
        pairing,
        confirm: Box::new(move || {
            question(
                &ui,
                json!({"kind":"invite","peer":name}),
                Instant::now() + Duration::from_secs(60),
                None,
                true,
            )
            .is_ok_and(|v| v == "yes")
        }),
    };
    let opening = Session::start_client(peer, config, inbox.destination, recovery, &queue, mode);
    tokio::select! {
        biased;
        _ = cancelled(round.ui, pairing) => Ok(None),
        session = opening => session.map_err(|error| {
            round.ui.lock().unwrap().journal.capture(Code::HandshakeFailed, "Session::start_client", &error);
            handshake_message(error.kind(), pairing && !invite, queue.pending(link.info().peer_id)).into()
        }),
    }
}

fn handshake_message(
    kind: std::io::ErrorKind,
    newly_paired: bool,
    unpairing: bool,
) -> &'static str {
    use std::io::ErrorKind;
    if unpairing {
        return "unpair_unconfirmed";
    }
    match kind {
        ErrorKind::Unsupported => "check_version",
        ErrorKind::ConnectionRefused => "rejected",
        ErrorKind::ConnectionAborted | ErrorKind::TimedOut if newly_paired => "paired_disconnected",
        ErrorKind::ConnectionAborted | ErrorKind::TimedOut => "check_network",
        _ => "connect_failed",
    }
}

#[test]
fn only_a_protocol_version_failure_suggests_checking_versions() {
    use std::io::ErrorKind::*;
    for kind in [ConnectionAborted, TimedOut] {
        assert_eq!(handshake_message(kind, true, false), "paired_disconnected");
        assert_eq!(handshake_message(kind, false, false), "check_network");
    }
    assert_eq!(handshake_message(Unsupported, true, false), "check_version");
    assert_eq!(
        handshake_message(Unsupported, false, true),
        "unpair_unconfirmed"
    );
    assert_eq!(
        handshake_message(ConnectionRefused, false, false),
        "rejected"
    );
    assert_eq!(
        handshake_message(InvalidData, true, false),
        "connect_failed"
    );
}

fn ready_session(
    round: &Round<'_>,
    device: &Device,
    link: &Connection,
    session: &Session,
    preflight: Option<Preflight>,
) -> Result<Ready> {
    let id = hex::encode(link.info().peer_id);
    let mut m = round.ui.lock().unwrap();
    m.journal.note(Code::Ready);
    if session.temporary() {
        link.end_on_disconnect();
        m.journal.note(Code::SessionReady);
        if session.remote() == "kindle" || preflight.is_some() {
            return Err("request_invalid".into());
        }
        return Ok(Ready {
            id,
            peer: device
                .display_name()
                .filter(|name| crate::host::valid(name))
                .unwrap_or(session.remote())
                .to_owned(),
            intent: Intent::Idle,
        });
    }
    m.update_pref(&id, |pref| pref.platform = session.remote().into())
        .map_err(err)?;
    let pref = &m.preferences[&id];
    let peer = if pref.broadcast.is_empty() {
        pref.platform.clone()
    } else {
        pref.broadcast.clone()
    };
    rows(&mut m, round.runtime, &BTreeMap::new());
    if let Some(p) = m
        .peers
        .iter_mut()
        .find(|p| p["id"] == id && p["online"] != true)
    {
        p["online"] = true.into();
        m.notify_view();
    }
    let intent = if let Some(preflight) = preflight {
        Intent::Send(preflight)
    } else if matches!(device.authentication(), D1Authentication::Resume(_))
        && session.remote() != "kindle"
    {
        Intent::Receive
    } else {
        Intent::Idle
    };
    Ok(Ready { id, peer, intent })
}
