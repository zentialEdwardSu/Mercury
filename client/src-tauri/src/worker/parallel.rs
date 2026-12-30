//! Transfer ownership of the authenticated connection AND its route leases.
//! Discovery is free to accept another peer as soon as this handoff completes.
use super::*;
use crate::host::{Code, Live, Operation, tasks::Scope};
use peer_runtime::{Connection, LinkSelection, PathKind, SessionPaths};
use tokio::task::JoinSet;

/// Treat LAN becoming mutually available during a Bluetooth fallback session
/// as high-speed link recovery and attempt one automatic upgrade per LAN arrival.
fn should_auto_upgrade_lan(
    candidates: &[LinkSelection],
    current_path: PathKind,
    temporary: bool,
    attempted: &mut bool,
) -> bool {
    let has_lan = candidates.iter().any(|c| c.path == PathKind::Lan);
    if !has_lan {
        *attempted = false;
        return false;
    }
    if !temporary && current_path == PathKind::Bluetooth && !*attempted {
        *attempted = true;
        return true;
    }
    false
}

pub(in crate::host) struct Handoff {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) link: Connection,
    pub(super) outgoing: Session,
    pub(super) incoming: Session,
    pub(super) intent: Intent,
    pub(super) monitors: JoinSet<()>,
    pub(super) base_paths: Option<SessionPaths>,
}

impl Round<'_> {
    pub(in crate::host) fn hand_off(
        &mut self,
        cleanup: impl FnOnce(bool) -> Result<()> + Send + 'static,
    ) {
        let Some(Handoff {
            id,
            name,
            link,
            mut outgoing,
            mut incoming,
            intent,
            mut monitors,
            base_paths,
        }) = self.handoff.take()
        else {
            if let Err(e) = cleanup(self.cleanup_ok) {
                self.cleanup_ok = false;
                let mut m = self.ui.lock().unwrap();
                m.error = Some(e);
                m.notify_view();
            }
            return;
        };
        let ui = self.ui.clone();
        let runtime = self.runtime.clone();
        let temporary = outgoing.temporary();
        let initial_path = link.peer().path_kind();
        let initial_carrier = link.peer().control_route().carrier;
        let direct = initial_path == PathKind::DirectWifi;
        let send = format!("out/{id}");
        let recv = format!("in/{id}");
        let receiving = matches!(&intent, Intent::Receive) && !temporary;
        let (upgrade_tx, mut upgrade_rx) = tokio::sync::mpsc::channel::<LinkSelection>(2);
        let (lan_tx, mut lan_rx) = tokio::sync::mpsc::channel::<crate::host::tasks::LanUpdate>(2);
        let candidates_rx = link.peer().subscribe_candidates();
        let initial_candidates = candidates_rx
            .as_ref()
            .map(|rx| rx.borrow().clone())
            .unwrap_or_default();
        let can_publish_lan = base_paths.is_some() && !temporary && candidates_rx.is_some();
        let mut changed = {
            let mut m = ui.lock().unwrap();
            let mut op = std::mem::replace(&mut m.current, Operation::idle());
            op.target = id.clone();
            op.temporary = temporary;
            op.invite = false;
            op.request = None;
            op.prompt = None;
            op.response = None;
            let idle = || Operation {
                temporary,
                target: id.clone(),
                ..Operation::idle()
            };
            let (out, inc) = if matches!(&intent, Intent::Send(_)) {
                (op, idle())
            } else if receiving {
                (idle(), op)
            } else {
                (idle(), idle())
            };
            m.jobs.insert(send.clone(), out);
            m.jobs.insert(recv.clone(), inc);
            m.live.insert(
                id.clone(),
                Live {
                    name: name.clone(),
                    temporary,
                    direct,
                    end: false,
                    route: initial_path,
                    carrier: initial_carrier,
                    upgrade_candidates: initial_candidates,
                    upgrade_tx: candidates_rx.is_some().then_some(upgrade_tx),
                    lan_tx: (can_publish_lan && initial_path == PathKind::Bluetooth)
                        .then_some(lan_tx),
                },
            );
            rows(&mut m, &runtime, &BTreeMap::new());
            m.notify_view();
            m.changed.subscribe()
        };
        let peer = link.peer().clone();
        tokio::spawn(async move {
            let (stop_extra_lan, mut extra_lan_stopped) = tokio::sync::oneshot::channel::<()>();
            let extra_lan_leases: Arc<
                std::sync::Mutex<Vec<Arc<dyn peer_platform::LocalInterfaceLease>>>,
            > = Arc::default();
            let extra_lan_guards: Arc<std::sync::Mutex<Vec<Box<dyn std::any::Any + Send>>>> =
                Arc::default();
            #[cfg(windows)]
            let lan_updater = (can_publish_lan && initial_path != PathKind::Lan).then(|| {
                let peer = peer.clone();
                let base = base_paths.clone().unwrap();
                let leases = extra_lan_leases.clone();
                tokio::spawn(async move {
                    while let Some(lan) =
                        crate::host::desktop::next_lan(&mut extra_lan_stopped).await
                    {
                        let loss = lan.lease.loss().clone();
                        let next = base.clone().with_picker_lan(lan.lease.clone(), lan.prefix);
                        if peer.update_session_paths(next).await.is_ok() {
                            leases.lock().unwrap().push(lan.lease);
                            let mut lost = loss.subscribe();
                            tokio::select! {
                                biased;
                                _ = &mut extra_lan_stopped => break,
                                _ = lost.wait_for(|v| *v) => {}
                            }
                        } else {
                            let _ = lan.lease.close();
                            tokio::select! {
                                biased;
                                _ = &mut extra_lan_stopped => break,
                                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                            }
                        }
                    }
                })
            });
            #[cfg(not(windows))]
            let _ = &mut extra_lan_stopped;
            let mobility = async {
                let mut candidates = candidates_rx;
                let mut last_path = peer.path_kind();
                let mut last_carrier = peer.control_route().carrier;
                let mut lan_upgrade_attempted = false;
                if let Some(rx) = &candidates {
                    let list = rx.borrow().clone();
                    if should_auto_upgrade_lan(
                        &list,
                        last_path,
                        temporary,
                        &mut lan_upgrade_attempted,
                    ) {
                        match peer.upgrade(LinkSelection::new(PathKind::Lan)).await {
                            Ok(()) => {
                                last_path = peer.path_kind();
                                last_carrier = peer.control_route().carrier;
                                let mut m = ui.lock().unwrap();
                                m.journal.detail(
                                    Code::RouteUpgraded,
                                    format!(
                                        "auto=true path={last_path:?} carrier={last_carrier:?}"
                                    ),
                                );
                                if let Some(live) = m.live.get_mut(&id) {
                                    live.route = last_path;
                                    live.carrier = last_carrier;
                                    live.direct = last_path == PathKind::DirectWifi;
                                    if last_path == PathKind::Lan {
                                        live.lan_tx = None;
                                    }
                                }
                                rows(&mut m, &runtime, &BTreeMap::new());
                                m.notify_view();
                            }
                            Err(error) => {
                                ui.lock().unwrap().journal.capture(
                                    Code::RouteUpgradeFailed,
                                    "ConnectedPeer::upgrade(auto)",
                                    &error,
                                );
                            }
                        }
                    }
                }
                loop {
                    let next_candidate = async {
                        match candidates.as_mut() {
                            Some(rx) => rx.changed().await.is_ok(),
                            None => std::future::pending().await,
                        }
                    };
                    tokio::select! {
                        Some((lease, prefix, guard)) = lan_rx.recv() => {
                            if let Some(base) = &base_paths {
                                let next = base.clone().with_picker_lan(lease.clone(), prefix);
                                if peer.update_session_paths(next).await.is_ok() {
                                    extra_lan_leases.lock().unwrap().push(lease);
                                    if let Some(guard) = guard {
                                        extra_lan_guards.lock().unwrap().push(guard);
                                    }
                                } else {
                                    let _ = lease.close();
                                }
                            } else {
                                let _ = lease.close();
                            }
                        }
                        ok = next_candidate => {
                            if !ok {
                                candidates = None;
                            }
                            let list = candidates.as_ref().map(|rx| rx.borrow().clone()).unwrap_or_default();
                            let mut current_path = peer.path_kind();
                            let mut current_carrier = peer.control_route().carrier;
                            let should_upgrade = should_auto_upgrade_lan(
                                &list,
                                current_path,
                                temporary,
                                &mut lan_upgrade_attempted,
                            );
                            if should_upgrade {
                                match peer.upgrade(LinkSelection::new(PathKind::Lan)).await {
                                    Ok(()) => {
                                        current_path = peer.path_kind();
                                        current_carrier = peer.control_route().carrier;
                                        last_path = current_path;
                                        last_carrier = current_carrier;
                                        let mut m = ui.lock().unwrap();
                                        m.journal.detail(
                                            Code::RouteUpgraded,
                                            format!("auto=true path={current_path:?} carrier={current_carrier:?}"),
                                        );
                                        if let Some(live) = m.live.get_mut(&id) {
                                            live.route = current_path;
                                            live.carrier = current_carrier;
                                            live.direct = current_path == PathKind::DirectWifi;
                                            live.upgrade_candidates = list;
                                            if current_path == PathKind::Lan {
                                                live.lan_tx = None;
                                            }
                                        }
                                        rows(&mut m, &runtime, &BTreeMap::new());
                                        m.notify_view();
                                        continue;
                                    }
                                    Err(error) => {
                                        ui.lock().unwrap().journal.capture(
                                            Code::RouteUpgradeFailed,
                                            "ConnectedPeer::upgrade(auto)",
                                            &error,
                                        );
                                    }
                                }
                            }
                            let mut m = ui.lock().unwrap();
                            if m.live.contains_key(&id) {
                                if current_path != last_path {
                                    m.journal.detail(
                                        Code::RouteFallback,
                                        format!("from={last_path:?} to={current_path:?}"),
                                    );
                                    last_path = current_path;
                                }
                                last_carrier = current_carrier;
                                if let Some(live) = m.live.get_mut(&id) {
                                    live.route = current_path;
                                    live.carrier = current_carrier;
                                    live.direct = current_path == PathKind::DirectWifi;
                                    live.upgrade_candidates = list;
                                }
                                rows(&mut m, &runtime, &BTreeMap::new());
                                m.notify_view();
                            }
                        }
                        Some(target) = upgrade_rx.recv() => {
                            match peer.upgrade(target).await {
                                Ok(()) => {
                                    let current_path = peer.path_kind();
                                    let current_carrier = peer.control_route().carrier;
                                    last_path = current_path;
                                    last_carrier = current_carrier;
                                    let mut m = ui.lock().unwrap();
                                    m.journal.detail(
                                        Code::RouteUpgraded,
                                        format!("auto=false path={current_path:?} carrier={current_carrier:?}"),
                                    );
                                    if let Some(live) = m.live.get_mut(&id) {
                                        live.route = current_path;
                                        live.carrier = current_carrier;
                                        live.direct = current_path == PathKind::DirectWifi;
                                        if current_path == PathKind::Lan {
                                            live.lan_tx = None;
                                        }
                                    }
                                    rows(&mut m, &runtime, &BTreeMap::new());
                                    m.notify_view();
                                }
                                Err(error) => {
                                    let mut m = ui.lock().unwrap();
                                    m.journal.capture(Code::RouteUpgradeFailed, "ConnectedPeer::upgrade", &error);
                                    m.error = Some("route_upgrade_failed".into());
                                    m.notify_view();
                                }
                            }
                        }
                        _ = tokio::time::sleep(Duration::from_millis(500)) => {
                            let current_path = peer.path_kind();
                            let current_carrier = peer.control_route().carrier;
                            if current_path != last_path || current_carrier != last_carrier {
                                let mut m = ui.lock().unwrap();
                                if current_path != last_path {
                                    m.journal.detail(
                                        Code::RouteFallback,
                                        format!("from={last_path:?} to={current_path:?}"),
                                    );
                                }
                                last_path = current_path;
                                last_carrier = current_carrier;
                                if let Some(live) = m.live.get_mut(&id) {
                                    live.route = current_path;
                                    live.carrier = current_carrier;
                                    live.direct = current_path == PathKind::DirectWifi;
                                }
                                rows(&mut m, &runtime, &BTreeMap::new());
                                m.notify_view();
                            }
                        }
                    }
                }
            };
            // The receipt can still be in flight while the host shows success.
            // Keep both actors alive until both lanes have been idle long enough.
            let watch = async {
                let mut idle = None;
                let started = Instant::now();
                loop {
                    let end = {
                        let m = ui.lock().unwrap();
                        let end = m.stopping
                            || m.installing
                            || (!temporary
                                && m.jobs[&recv].stage == "awaiting_files"
                                && started.elapsed() > Duration::from_secs(300))
                            || m.live.get(&id).is_none_or(|l| l.end)
                            || m.peers
                                .iter()
                                .any(|p| p["id"] == id && p["forgetPending"] == true);
                        if temporary || m.jobs[&send].busy || m.jobs[&recv].busy {
                            idle = None;
                        } else {
                            idle.get_or_insert_with(|| Instant::now() + Duration::from_secs(6));
                        }
                        end
                    };
                    if end {
                        break;
                    }
                    tokio::select! {
                        _=changed.changed()=>{},
                        _=wait_until(idle)=>{
                            let mut m=ui.lock().unwrap();
                            if !m.jobs[&send].busy && !m.jobs[&recv].busy {
                                if let Some(live)=m.live.get_mut(&id) {
                                    live.end=true;
                                }
                                break;
                            }
                        },
                        _=tokio::time::sleep(Duration::from_millis(500))=>{},
                    }
                }
                peer.request_close();
            };
            let send_intent = if receiving { Intent::Idle } else { intent };
            let recv_intent = if receiving {
                Intent::Receive
            } else {
                Intent::Idle
            };
            {
                let lanes = async {
                    tokio::join!(
                        lane(&ui, &id, &name, &send, &mut outgoing, send_intent),
                        lane(&ui, &id, &name, &recv, &mut incoming, recv_intent)
                    );
                };
                tokio::pin!(lanes);
                tokio::pin!(mobility);
                tokio::select! {
                    ()=&mut lanes=>(),
                    ()=&mut mobility=>(),
                    ()=watch=>lanes.await,
                }
            }
            drop(stop_extra_lan);
            #[cfg(windows)]
            if let Some(task) = lan_updater {
                let _ = task.await;
            }
            {
                // Invalidate the temporary authorization before asynchronous
                // station restoration. Keep the radio reserved until cleanup.
                let mut m = ui.lock().unwrap();
                if let Some(live) = m.live.get_mut(&id) {
                    live.end = true;
                }
                if temporary {
                    m.queue.retain(|op| op.target != id || !op.temporary);
                    rows(&mut m, &runtime, &BTreeMap::new());
                    m.notify_view();
                }
                m.wake();
            }
            monitors.shutdown().await;
            tokio::join!(outgoing.shutdown(), incoming.shutdown());
            let closed = link.shutdown().await.is_ok();
            let extra_leases = std::mem::take(&mut *extra_lan_leases.lock().unwrap());
            let extra_guards = std::mem::take(&mut *extra_lan_guards.lock().unwrap());
            let restored = tokio::task::spawn_blocking(move || {
                for lease in extra_leases {
                    let _ = lease.close();
                }
                drop(extra_guards);
                cleanup(closed)
            })
            .await;
            let mut m = ui.lock().unwrap();
            m.live.remove(&id);
            m.last_seen.insert(id.clone(), Instant::now());
            for key in [&send, &recv] {
                let mut job = m.jobs.remove(key).unwrap();
                if !temporary && !job.cancel && !m.stopping && job.reconnect.is_some() {
                    m.retry_job(job, direct || !closed || !matches!(restored, Ok(Ok(()))));
                } else if !temporary
                    && job.problem.is_some()
                    && !job.cancel
                    && job.wire_id.is_some()
                    && key == &recv
                {
                    job.busy = true;
                    job.closing = false;
                    job.request = None;
                    job.stage = "failed";
                    m.queue.push_back(job);
                } else {
                    m.partial(job);
                }
            }
            if !closed || !matches!(restored, Ok(Ok(()))) {
                m.error = Some("check_network".into());
            }
            #[cfg(all(test, windows))]
            m.probe_lan.take();
            rows(&mut m, &runtime, &BTreeMap::new());
            m.schedule();
            m.notify_view();
            m.wake();
        });
    }
}

async fn lane(
    ui: &Shared,
    id: &str,
    name: &str,
    key: &str,
    session: &mut Session,
    mut intent: Intent,
) {
    loop {
        let result = exchange::scoped(ui, id, name, session, intent, Some(key)).await;
        {
            let mut m = Scope::lock(ui, Some(key));
            if let Err(error) = result
                && !m.cancel
                && !m.stopping
            {
                if m.problem.is_none()
                    && m.reconnect.is_none()
                    && let Some(a) = m.active.clone()
                {
                    m.retain_failure(&a, &error);
                }
                m.error = Some(error);
            }
            if session.closed() || m.stopping || m.reconnect.is_some() || m.problem.is_some() {
                m.notify_view();
                break;
            }
            if m.request.is_some() {
                intent = Intent::Idle;
                continue;
            }
            let next = Operation {
                target: id.to_owned(),
                temporary: session.temporary(),
                ..Operation::idle()
            };
            let job = std::mem::replace(&mut m.current, next);
            m.partial(job);
            m.notify_view();
            m.wake();
        }
        intent = Intent::Idle;
        tokio::task::yield_now().await;
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use mercury_core::{ClientMode, Recovery};
    use std::{fs, sync::Mutex};

    fn attach(m: &mut Model, id: &str) {
        m.live.insert(
            id.into(),
            Live {
                name: id.into(),
                temporary: true,
                direct: false,
                end: false,
                route: PathKind::Lan,
                carrier: Carrier::Tcp,
                upgrade_candidates: Vec::new(),
                upgrade_tx: None,
                lan_tx: None,
            },
        );
        m.preferences.entry(id.into()).or_default().automatic = true;
        m.peers
            .push(json!({"id":id,"name":id,"online":true,"paired":true,"temporary":true}));
        for dir in ["in", "out"] {
            m.jobs.insert(
                format!("{dir}/{id}"),
                Operation {
                    target: id.into(),
                    temporary: true,
                    ..Operation::idle()
                },
            );
        }
    }
    #[test]
    fn bluetooth_to_lan_auto_upgrade_triggers_once_per_lan_arrival() {
        let lan = [LinkSelection::new(PathKind::Lan)];
        let bt = [LinkSelection::exact(PathKind::Bluetooth, Carrier::Rfcomm)];
        let mut attempted = false;
        assert!(!should_auto_upgrade_lan(
            &bt,
            PathKind::Bluetooth,
            false,
            &mut attempted
        ));
        assert!(should_auto_upgrade_lan(
            &lan,
            PathKind::Bluetooth,
            false,
            &mut attempted
        ));
        // Do not loop if the same LAN candidate remains after an unsuccessful attempt.
        assert!(!should_auto_upgrade_lan(
            &lan,
            PathKind::Bluetooth,
            false,
            &mut attempted
        ));
        // Once LAN disappears and a fresh LAN arrives, allow auto-upgrade again.
        assert!(!should_auto_upgrade_lan(
            &bt,
            PathKind::Bluetooth,
            false,
            &mut attempted
        ));
        assert!(should_auto_upgrade_lan(
            &lan,
            PathKind::Bluetooth,
            false,
            &mut attempted
        ));
        // Never auto-upgrade temporary sessions or already-IP sessions.
        let mut temp_attempted = false;
        assert!(!should_auto_upgrade_lan(
            &lan,
            PathKind::Bluetooth,
            true,
            &mut temp_attempted
        ));
        assert!(!should_auto_upgrade_lan(
            &lan,
            PathKind::DirectWifi,
            false,
            &mut temp_attempted
        ));
    }

    #[test]
    fn fresh_send_waits_for_a_draining_peer_but_duplex_can_reuse_it() {
        let root = tempfile::tempdir().unwrap();
        let mut m = Model::load(root.path()).unwrap();
        attach(&mut m, "phone");
        m.live.get_mut("phone").unwrap().temporary = false;
        for op in m.jobs.values_mut() {
            op.temporary = false;
        }
        for peer in &mut m.peers {
            peer["temporary"] = false.into();
        }
        m.add_content(&json!({"text":"still in draft"})).unwrap();
        m.reserve("phone", true, false).unwrap();
        assert_eq!(m.queue.len(), 1);
        assert!(!m.jobs["out/phone"].busy);
        let incoming = m.jobs.get_mut("in/phone").unwrap();
        incoming.busy = true;
        incoming.active = Some(json!({"incoming":true,"phase":"receiving"}));
        m.schedule();
        assert!(m.queue.is_empty());
        assert!(m.jobs["out/phone"].busy);
    }

    #[test]
    fn a_lan_candidate_that_needs_a_radio_switch_waits_without_losing_its_selection() {
        let root = tempfile::tempdir().unwrap();
        let mut m = Model::load(root.path()).unwrap();
        attach(&mut m, "phone");
        m.peers
            .push(json!({"id":"other","online":true,"paired":true}));
        m.lan_peers.insert("other".into());
        m.add_content(&json!({"text":"pending"})).unwrap();
        m.reserve("other", true, false).unwrap();
        let original = m.operation_id.clone();
        m.request.take();
        assert!(!m.allow_direct());
        assert!(m.waiting_direct);
        m.defer_direct();
        m.schedule();
        assert!(!m.busy);
        assert_eq!(m.queue[0].operation_id, original);
        m.live.clear();
        m.schedule();
        assert_eq!(m.operation_id, original);
        assert_eq!(m.request, Some(("other".into(), true)));
        assert_eq!(m.selection.len(), 1);
        assert!(m.allow_direct());
    }
    #[test]
    fn a_live_invitation_blocks_only_conflicting_routes_and_shares_outbox_lifetimes() {
        let root = tempfile::tempdir().unwrap();
        let mut m = Model::load(root.path()).unwrap();
        attach(&mut m, "phone");
        m.peers
            .push(json!({"id":"tablet","online":true,"paired":true}));
        m.peers
            .push(json!({"id":"lan","online":true,"paired":true}));
        m.lan_peers.insert("lan".to_owned());
        m.add_content(&json!({"text":"example text"})).unwrap();
        let item = m.draft.files[0].clone();
        m.reserve("tablet", true, false).unwrap();
        m.reserve("phone", true, false).unwrap();
        m.reserve("lan", true, false).unwrap();
        assert_eq!(m.queue.len(), 1);
        assert_eq!(m.current.target, "lan");
        assert_eq!(m.snapshot()["tasks"].as_array().unwrap().len(), 3);
        m.sent(&item, "lan");
        m.current = Operation::idle();
        m.collect_payloads();
        assert!(item.path.is_file());
        m.jobs.get_mut("out/phone").unwrap().busy = false;
        m.schedule();
        assert_eq!(m.queue.len(), 1);
        m.live.clear();
        m.schedule();
        assert!(m.queue.is_empty());
        assert_eq!(m.current.target, "tablet");
        assert_eq!(fs::read_to_string(&item.path).unwrap(), "example text");
        m.current = Operation::idle();
        m.collect_payloads();
        assert!(!item.path.exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn temporary_host_duplex_manual_decisions_even_in_background_and_fifo() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pc = PeerRuntime::open(root.join("pc")).unwrap();
        let phone = PeerRuntime::open(root.join("phone")).unwrap();
        let mut host = phone
            .host_quic("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let invite = host.open_invitation().unwrap();
        let local = pc
            .client()
            .pair(host.local_addr(), invite.code())
            .await
            .unwrap();
        let remote = host.accept().await.unwrap();
        let setup = |id: &str| {
            let work = root.join(id);
            fs::create_dir_all(&work).unwrap();
            let mut m = Model::load(&work).unwrap();
            attach(&mut m, id);
            let q = m.forget.clone();
            (Arc::new(Mutex::new(m)), q)
        };
        let (a, q1) = setup("phone-id");
        let (b, q2) = setup("pc-id");
        let config = |central| Config {
            platform: if central { "windows" } else { "android" }.into(),
            central,
            network: "auto".into(),
            nonce: [0; 4],
            remote: None,
            kindle: false,
            disrupted: false,
            inbox: root.join(if central { "pc-in" } else { "phone-in" }),
        };
        let mode = |invite| ClientMode {
            invite,
            pairing: false,
            confirm: Box::new(|| true),
        };
        let (a_session, b_session) = tokio::join!(
            Session::start_client(
                local.clone(),
                config(true),
                None,
                Recovery::default(),
                &q1,
                mode(true)
            ),
            Session::start_client(
                remote,
                config(false),
                None,
                Recovery::default(),
                &q2,
                mode(false)
            ),
        );
        let mut runners = JoinSet::new();
        for (model, id, session) in [
            (a.clone(), "phone-id", a_session),
            (b.clone(), "pc-id", b_session),
        ] {
            let mut out = session.unwrap().unwrap();
            let incoming = out.take_receiver().unwrap();
            for (key, mut s) in [(format!("out/{id}"), out), (format!("in/{id}"), incoming)] {
                let ui = model.clone();
                runners.spawn(async move {
                    lane(&ui, id, id, &key, &mut s, Intent::Idle).await;
                });
            }
        }
        for (ui, id) in [(&a, "phone-id"), (&b, "pc-id")] {
            let mut m = ui.lock().unwrap();
            m.add_content(&json!({"text":id})).unwrap();
            m.reserve(id, true, false).unwrap();
            if id == "phone-id" {
                m.reserve(id, true, false).unwrap();
            }
            m.set_tray(true);
        }
        let exercise = async {
            let mut approvals = 0;
            loop {
                for (ui, runtime) in [(&a, &pc), (&b, &phone)] {
                    let mut m = ui.lock().unwrap();
                    m.schedule();
                    if let Some(p) = m.pending_prompt().cloned() {
                        assert_eq!(p["kind"], "receive");
                        approvals += 1;
                        m.act("respond", json!({"id":p["id"],"value":"yes"}), runtime)
                            .unwrap();
                    }
                }
                if a.lock().unwrap().completions.len() == 3
                    && b.lock().unwrap().completions.len() == 3
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(approvals, 3);
            for ui in [&a, &b] {
                let mut m = ui.lock().unwrap();
                let v = m.snapshot();
                assert!(v["tasks"].as_array().unwrap().is_empty());
                for panel in v["completions"].as_array().unwrap() {
                    assert!(m.history.iter().any(|r| r["id"] == panel["files"][0]["id"]));
                }
                assert_eq!(m.history.len(), 3);
            }
            local.close();
            while let Some(done) = runners.join_next().await {
                done.unwrap();
            }
        };
        if tokio::time::timeout(Duration::from_secs(12), exercise)
            .await
            .is_err()
        {
            panic!(
                "stalled: a={} b={}",
                a.lock().unwrap().snapshot(),
                b.lock().unwrap().snapshot()
            );
        }
    }
}
