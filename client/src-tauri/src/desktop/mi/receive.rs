use super::*;
use mc_daemon::{
    NativeEvent,
    receive_probe::{self, OfferMode, ReceiveOptions, ServiceCommand},
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, RecvTimeoutError, Sender},
};

const DECISION: Duration = Duration::from_secs(60);
const INACTIVE: Duration = Duration::from_secs(90);

// v0.3.1 tags approvals with an ID, but progress and completion events
// only carry stream IDs. Admit exactly one incoming batch at a time.
struct Offer {
    id: u64,
    did: String,
    single_name: Option<String>,
    accepted: bool,
    expires: Instant,
    received: u64,
}

// Release the Windows pin before TempDir removes this directory.
struct Stage {
    _guard: fs::File,
    dir: tempfile::TempDir,
}

impl Stage {
    fn create(parent: &Path) -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix(".mercury-mi-")
            .tempdir_in(parent)?;
        Ok(Self {
            _guard: desktop::state::pin(dir.path(), 0)?,
            dir,
        })
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }
}

struct Receiver {
    commands: Sender<ServiceCommand>,
    peers: BTreeMap<String, (SocketAddr, usize)>,
    offer: Option<Offer>,
    retire: bool,
    inbox: PathBuf,
    _inbox_guard: fs::File,
    idle: Stage,
    stage: Option<Stage>,
}

impl Receiver {
    fn open(root: &Path, inbox: PathBuf, commands: Sender<ServiceCommand>) -> io::Result<Self> {
        let guard = desktop::state::pin(&inbox, 0)?;
        Ok(Self {
            commands,
            inbox,
            _inbox_guard: guard,
            // Express opens a directory during the handshake, before
            // approval. Keep it isolated in Mercury's private state.
            idle: Stage::create(root)?,
            stage: None,
            peers: BTreeMap::new(),
            offer: None,
            retire: false,
        })
    }

    fn start_batch(&mut self) -> io::Result<()> {
        let stage = Stage::create(&self.inbox)?;
        // Commands are FIFO. Switch all live data sockets before accepting.
        self.commands
            .send(ServiceCommand::SetInboxDir(stage.path().to_owned()))
            .map_err(|_| io::Error::other("mi_failed"))?;
        self.stage = Some(stage);
        Ok(())
    }

    fn respond(&self, offer_id: u64, accept: bool) {
        let _ = self
            .commands
            .send(ServiceCommand::RespondFileOffer { offer_id, accept });
    }

    fn event(&mut self, m: &mut Model, event: NativeEvent) {
        match event {
            NativeEvent::ServerStarted { port, .. } => {
                #[cfg(test)]
                {
                    m.mi.port = Some(port);
                }
                #[cfg(not(test))]
                let _ = port;
                m.mi_status("on");
                m.journal.note(Code::MiListening);
            }
            NativeEvent::PeerConnected {
                peer_did,
                peer_addr,
                ..
            } => {
                if let Ok(endpoint) = peer_addr.parse::<SocketAddr>()
                    && self.peers.len() < 64
                {
                    m.journal.note(Code::MiConnected);
                    let (address, links) = self.peers.entry(peer_did).or_insert((endpoint, 0));
                    // A previous primary link may expire during a later
                    // batch from the same phone. Disconnect events lack ports.
                    if address.ip() != endpoint.ip() {
                        address.set_port(0);
                    }
                    *links = links.saturating_add(1);
                }
            }
            NativeEvent::PeerDisconnected { peer_did } => {
                if let Some((_, links)) = self.peers.get_mut(&peer_did)
                    && *links > 1
                {
                    *links -= 1;
                    return;
                }
                self.peers.remove(&peer_did);
                if self.offer.as_ref().is_some_and(|o| o.did == peer_did) {
                    self.fail(m);
                }
            }
            NativeEvent::FileTransferApprovalRequested {
                offer_id,
                peer_did,
                sender_name,
                file_count,
                total_bytes,
                summary,
            } => {
                if self.offer.is_some()
                    || self.retire
                    || !m.mi.enabled
                    || m.stopping
                    || m.installing
                {
                    self.respond(offer_id, false);
                    m.journal
                        .detail(Code::Declined, "Xiaomi Share receiver busy".into());
                    return;
                }
                if !self
                    .peers
                    .get(&peer_did)
                    .is_some_and(|&(addr, _)| on_lan(addr))
                {
                    self.respond(offer_id, false);
                    m.journal.detail(
                        Code::Declined,
                        "Xiaomi Share peer outside the local subnet".into(),
                    );
                    return;
                }
                if !(1..=10_000).contains(&file_count)
                    || total_bytes > i64::MAX as u64
                    || summary.chars().any(mercury_core::book::invisible)
                    || summary.len() > 512
                    || (file_count == 1 && mercury_core::book::canonical(&summary, false).is_err())
                {
                    self.respond(offer_id, false);
                    m.journal
                        .detail(Code::Declined, "Invalid Xiaomi Share file metadata".into());
                    return;
                }
                if !self.has_space(total_bytes) {
                    self.respond(offer_id, false);
                    m.journal.note(Code::Space);
                    m.error = Some("no_space".into());
                    m.notify_view();
                    return;
                }
                let sender = if valid(&sender_name) {
                    sender_name
                } else {
                    "HyperOS".into()
                };
                let mut op = Operation {
                    stage: "asking",
                    busy: true,
                    target: IN.into(),
                    total: file_count,
                    size: total_bytes,
                    ..Operation::idle()
                };
                op.active = Some(
                    json!({"name":summary,"peer":sender,"incoming":true,"bytes":0,
                                       "size":total_bytes,"phase":"asking","index":1,"count":file_count}),
                );
                m.jobs.insert(IN.into(), op);
                m.swap_operation(IN);
                m.journal.note(Code::MiApproval);
                m.ask(
                    json!({"kind":"receive","peer":sender,"message":summary,"protocol":"lyra",
                             "size":total_bytes,"count":file_count}),
                );
                m.swap_operation(IN);
                self.offer = Some(Offer {
                    id: offer_id,
                    did: peer_did,
                    single_name: (file_count == 1).then_some(summary),
                    accepted: false,
                    expires: Instant::now() + DECISION,
                    received: 0,
                });
            }
            NativeEvent::FileTransferProgress {
                filename,
                transferred_bytes,
                ..
            } => {
                if let Some(offer) = self.offer.as_mut().filter(|o| o.accepted) {
                    offer.expires = Instant::now() + INACTIVE;
                    let op = m.jobs.get_mut(IN).unwrap();
                    let active = op.active.as_mut().unwrap();
                    active["name"] = filename.into();
                    active["phase"] = "receiving".into();
                    active["bytes"] = transferred_bytes.min(op.size - offer.received).into();
                    m.notify_view();
                }
            }
            NativeEvent::FileReceived {
                path,
                filename,
                bytes,
                ..
            } => {
                let Some(offer) = self.offer.as_ref().filter(|o| o.accepted) else {
                    self.retire = true;
                    self.fail(m);
                    return;
                };
                let job = &m.jobs[IN];
                let last = job.receipts.len() + 1 == job.total;
                if offer
                    .single_name
                    .as_ref()
                    .is_some_and(|expected| expected != &filename)
                    || Path::new(&path).file_name() != Some(filename.as_ref())
                    || bytes > job.size - offer.received
                    || (last && bytes != job.size - offer.received)
                {
                    self.fail(m);
                    return;
                }
                let Ok(saved) = self.publish(Path::new(&path), bytes) else {
                    self.fail(m);
                    return;
                };
                if last {
                    // Clear the batch before open-after-receive shows Explorer.
                    let _ = self
                        .commands
                        .send(ServiceCommand::SetInboxDir(self.idle.path().to_owned()));
                    self.stage = None;
                    self.offer = None;
                }
                m.swap_operation(IN);
                let peer = m.active.as_ref().unwrap()["peer"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                m.saved(&saved, &peer, last);
                m.active.as_mut().unwrap()["bytes"] = 0.into();
                if last {
                    let total = m.total;
                    m.complete_transfer(
                        saved.file_name().unwrap().to_str().unwrap(),
                        &peer,
                        true,
                        total,
                    );
                }
                m.swap_operation(IN);
                if last {
                    m.journal.note(Code::ReceiveDone);
                    m.finish_mi(IN, None);
                } else {
                    let offer = self.offer.as_mut().unwrap();
                    offer.received += bytes;
                    offer.expires = Instant::now() + INACTIVE;
                    m.notify_view();
                }
            }
            NativeEvent::FileReceiveFailed { .. } => self.fail(m),
            _ => {}
        }
    }

    fn has_space(&self, bytes: u64) -> bool {
        mercury_core::available_space(&self.inbox)
            .is_ok_and(|space| space >= bytes.saturating_add(8 * 1024 * 1024))
    }

    // Only publish a verified, flat file from the service's own staging
    // directory. Create a new link atomically and never replace an inbox item.
    fn publish(&self, path: &Path, bytes: u64) -> Result<PathBuf> {
        let stage = self.stage.as_ref().ok_or("invalid_source")?;
        if path.parent() != Some(stage.path())
            || !path.is_file()
            || path.metadata().map_err(err)?.len() != bytes
        {
            return Err("invalid_source".into());
        }
        Model::stamp(path)?;
        let leaf = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("unsafe_name")?;
        let name = mercury_core::book::canonical(leaf, false).map_err(err)?;
        let (base, ext) = name.split_at(name.rfind('.').unwrap_or(name.len()));
        for n in 0..10_000 {
            let dest = if n == 0 {
                self.inbox.join(&name)
            } else {
                self.inbox.join(format!("{base} ({n}){ext}"))
            };
            match fs::hard_link(path, &dest) {
                Ok(()) => {
                    let _ = fs::remove_file(path);
                    return Ok(dest);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(err(e)),
            }
        }
        Err("io".into())
    }

    fn fail(&mut self, m: &mut Model) {
        if let Some(offer) = self.offer.take() {
            if !offer.accepted {
                self.respond(offer.id, false);
            } else {
                // Discard the failed listener and its staging directory
                // after joining the worker so no writer can recreate it.
                self.retire = true;
            }
            m.journal
                .detail(Code::Failed, "Xiaomi Share receive interrupted".into());
            m.finish_mi(IN, Some("mi_failed"));
        }
    }

    fn tick(&mut self, m: &mut Model) {
        let Some(offer) = &self.offer else { return };
        if Instant::now() >= offer.expires {
            m.journal.note(Code::Expired);
            self.fail(m);
            return;
        }
        if offer.accepted {
            return;
        }
        let job = m.jobs.get_mut(IN).unwrap();
        let Some(answer) = job.response.take() else {
            return;
        };
        let offer_id = offer.id;
        let accept = answer == "yes"
            && m.mi.enabled
            && !m.stopping
            && !m.installing
            && self.has_space(job.size)
            && self
                .peers
                .get(&offer.did)
                .is_some_and(|&(addr, _)| on_lan(addr))
            && self.start_batch().is_ok();
        self.respond(offer_id, accept);
        if accept {
            m.journal.note(Code::Accepted);
            let offer = self.offer.as_mut().unwrap();
            offer.accepted = true;
            offer.expires = Instant::now() + INACTIVE;
            job.stage = "receiving";
            job.active.as_mut().unwrap()["phase"] = "waiting".into();
            m.notify_view();
        } else {
            m.journal.note(if answer == "yes" {
                Code::Failed
            } else {
                Code::Rejected
            });
            self.offer = None;
            m.finish_mi(
                IN,
                Some(if answer == "yes" {
                    "mi_failed"
                } else {
                    "rejected"
                }),
            );
        }
    }
}

pub(super) fn run(ui: &Shared, storage: &Storage) {
    loop {
        let (generation, name, identity) = {
            let mut m = ui.lock().unwrap();
            while !m.mi.enabled && !m.stopping {
                let wake = m.wake_blocking.clone();
                m = wake.wait(m).unwrap();
            }
            if m.stopping {
                return;
            }
            (m.mi.generation, m.draft.name.clone(), m.mi.identity)
        };
        let result = storage
            .inbox()
            .and_then(|inbox| serve(ui, generation, &name, identity, inbox, None));
        if result.is_err() {
            let mut m = ui.lock().unwrap();
            if m.stopping {
                return;
            }
            if m.mi.generation != generation {
                continue;
            }
            m.mi_status("error");
            m.journal.detail(
                Code::SourceUnavailable,
                "Xiaomi Share listener stopped".into(),
            );
            let until = Instant::now() + Duration::from_secs(5);
            while !m.stopping && m.mi.generation == generation && Instant::now() < until {
                start_next(ui, &mut m);
                let wake = m.wake_blocking.clone();
                m = wake
                    .wait_timeout(m, until.saturating_duration_since(Instant::now()))
                    .unwrap()
                    .0;
            }
        }
    }
}

pub(super) fn serve(
    ui: &Shared,
    generation: u64,
    name: &str,
    identity: DidShort,
    inbox: PathBuf,
    phone: Option<IpAddr>,
) -> io::Result<()> {
    let (commands, rx) = mpsc::channel();
    // In mc-daemon auto_accept=false rejects *all* offers. Queue this policy
    // before binding so the first loop processes it before reading a Hello.
    commands
        .send(ServiceCommand::SetTransferApproval {
            require_approval: true,
        })
        .unwrap();
    let root = ui.lock().unwrap().root.clone();
    let mut receiver = Receiver::open(&root, inbox, commands)?;
    // The responder joins multicast groups only at startup. Rebind on
    // address changes once an accepted batch has finished.
    let addresses = mc_discovery::socket::local_ipv4();
    let mut check_network = Instant::now() + Duration::from_secs(4);
    let options = ReceiveOptions {
        template: None,
        identity,
        name,
        phone,
        port: 0,
        duration: None,
        offer_mode: OfferMode::ReceiveFiles,
        inbox_dir: receiver.idle.path().to_owned(),
        auto_accept: true,
        clipboard: false,
        external_clipboard: false,
        notification_sync: false,
        discoverable_by_everyone: true,
        identity_bundle: None,
    };
    let stop = AtomicBool::new(false);
    let (tx, events) = mpsc::sync_channel(128);
    thread::scope(|scope| {
        let flag = &stop;
        let listener = scope.spawn(move || {
            receive_probe::run_with_stop_and_commands(
                &options,
                flag,
                Some(&rx),
                Some(&|event| {
                    let _ = tx.send(event);
                }),
            )
            .map(|_| ())
            .map_err(|e| io::Error::other(e.to_string()))
        });
        loop {
            let event = events.recv_timeout(Duration::from_millis(100));
            let changed = receiver.offer.is_none() && Instant::now() >= check_network && {
                check_network = Instant::now() + Duration::from_secs(4);
                mc_discovery::socket::local_ipv4() != addresses
            };
            let mut m = ui.lock().unwrap();
            if m.stopping || !m.mi.enabled || generation != m.mi.generation {
                receiver.fail(&mut m);
                break;
            }
            match event {
                Ok(event) => receiver.event(&mut m, event),
                Err(RecvTimeoutError::Disconnected) => {
                    receiver.fail(&mut m);
                    break;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            receiver.tick(&mut m);
            if (changed || receiver.retire || m.draft.name != name) && receiver.offer.is_none() {
                m.mi_status("starting");
                if changed {
                    m.mi.reload();
                    m.wake();
                }
                break;
            }
            start_next(ui, &mut m);
        }
        stop.store(true, Ordering::Relaxed);
        drop(events);
        listener.join().map_err(|_| io::Error::other("mi_failed"))?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(offer_id: u64) -> NativeEvent {
        NativeEvent::FileTransferApprovalRequested {
            offer_id,
            peer_did: "ABCD1234".into(),
            sender_name: "Phone".into(),
            file_count: 1,
            total_bytes: 4,
            summary: "note.txt".into(),
        }
    }

    #[test]
    fn consecutive_photos_require_new_approval_and_release_only_their_own_directory() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("inbox");
        let other = inbox.join(".mercury-mi-untouched");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("original"), b"keep").unwrap();
        let mut m = Model::load(dir.path()).unwrap();
        m.set_mi_share(true).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut r = Receiver::open(dir.path(), inbox.clone(), tx).unwrap();
        r.event(
            &mut m,
            NativeEvent::PeerConnected {
                peer_did: "ABCD1234".into(),
                peer_addr: "127.0.0.1:4567".into(),
                same_account: false,
                device_type: None,
            },
        );
        for id in 1..=2 {
            let mut request = offer(id);
            if let NativeEvent::FileTransferApprovalRequested { summary, .. } = &mut request {
                *summary = "IMG_0123.jpg".into();
            }
            r.event(&mut m, request);
            assert_eq!(m.pending_prompt().unwrap()["message"], "IMG_0123.jpg");
            assert!(r.stage.is_none() && rx.try_recv().is_err());
            let job = m.jobs.get_mut(IN).unwrap();
            job.prompt = None;
            job.response = Some("yes".into());
            r.tick(&mut m);
            let stage = r.stage.as_ref().unwrap().path().to_owned();
            assert!(
                matches!(rx.try_recv(), Ok(ServiceCommand::SetInboxDir(path)) if path == stage)
            );
            assert!(
                matches!(rx.try_recv(), Ok(ServiceCommand::RespondFileOffer { offer_id, accept: true }) if offer_id == id)
            );
            let photo = stage.join("IMG_0123.jpg");
            fs::write(&photo, [id as u8; 4]).unwrap();
            r.event(
                &mut m,
                NativeEvent::FileReceived {
                    stream_id: 1,
                    path: photo.display().to_string(),
                    filename: "IMG_0123.jpg".into(),
                    bytes: 4,
                    sha256_hex: String::new(),
                },
            );
            assert!(
                matches!(rx.try_recv(), Ok(ServiceCommand::SetInboxDir(path)) if path == r.idle.path())
            );
            assert!(!stage.exists());
            assert!(!m.working());
            assert_eq!(fs::read_dir(&inbox).unwrap().count(), id as usize + 1);
        }
        assert_eq!(fs::read(inbox.join("IMG_0123.jpg")).unwrap(), [1; 4]);
        assert_eq!(fs::read(inbox.join("IMG_0123 (1).jpg")).unwrap(), [2; 4]);
        assert_eq!(fs::read(other.join("original")).unwrap(), b"keep");
    }

    #[test]
    fn overlapping_offers_cannot_inherit_a_decision_or_an_expired_grant() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = Model::load(dir.path()).unwrap();
        m.set_mi_share(true).unwrap();
        let (tx, rx) = mpsc::channel();
        let inbox = dir.path().join("inbox");
        fs::create_dir(&inbox).unwrap();
        let mut r = Receiver::open(dir.path(), inbox.clone(), tx).unwrap();
        let idle = r.idle.path().to_owned();
        assert_eq!(fs::read_dir(&inbox).unwrap().count(), 0);
        let hello = NativeEvent::PeerConnected {
            peer_did: "ABCD1234".into(),
            peer_addr: "127.0.0.1:4567".into(),
            same_account: false,
            device_type: None,
        };
        r.event(&mut m, hello.clone());
        r.event(&mut m, offer(1));
        let prompt = m.pending_prompt().unwrap().clone();
        r.event(&mut m, offer(2));
        assert_eq!(m.pending_prompt(), Some(&prompt));
        assert!(matches!(
            rx.try_recv(),
            Ok(ServiceCommand::RespondFileOffer {
                offer_id: 2,
                accept: false
            })
        ));
        r.offer.as_mut().unwrap().expires = Instant::now();
        r.tick(&mut m);
        assert!(matches!(
            rx.try_recv(),
            Ok(ServiceCommand::RespondFileOffer {
                offer_id: 1,
                accept: false
            })
        ));
        assert!(!m.working());
        assert!(m.pending_prompt().is_none());
        assert_eq!(fs::read_dir(&inbox).unwrap().count(), 0);

        r.event(&mut m, hello);
        r.event(&mut m, offer(3));
        m.jobs.get_mut(IN).unwrap().response = Some("yes".into());
        r.tick(&mut m);
        let stage = r.stage.as_ref().unwrap().path().to_owned();
        assert_eq!(stage.parent(), Some(inbox.as_path()));
        assert!(matches!(rx.try_recv(), Ok(ServiceCommand::SetInboxDir(dir)) if dir == stage));
        assert!(matches!(
            rx.try_recv(),
            Ok(ServiceCommand::RespondFileOffer {
                offer_id: 3,
                accept: true
            })
        ));
        r.event(
            &mut m,
            NativeEvent::PeerDisconnected {
                peer_did: "ABCD1234".into(),
            },
        );
        assert!(m.working());
        r.offer.as_mut().unwrap().expires = Instant::now();
        r.tick(&mut m);
        assert!(r.retire && !m.working());
        let late = stage.join("note.txt");
        fs::write(&late, "late").unwrap();
        r.event(
            &mut m,
            NativeEvent::FileReceived {
                stream_id: 1,
                path: late.display().to_string(),
                filename: "note.txt".into(),
                bytes: 4,
                sha256_hex: String::new(),
            },
        );
        drop(r);
        assert!(!idle.exists());
        assert!(!stage.exists());
        assert_eq!(fs::read_dir(&inbox).unwrap().count(), 0);
        assert!(m.completions.is_empty());
    }
}
