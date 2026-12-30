use crate::{
    ForgetQueue, Offer, book,
    storage::{self, Commit, Publication, ReceiveDestination, SavedDestination},
    wire::{self, Result},
};
use peer_runtime::{ConnectedPeer, Event, IncomingCall, IncomingPipe};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::File,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    task::{JoinHandle, JoinSet},
    time::{Instant, timeout},
};

mod batch;
mod batch_flow;
mod driver;
mod duplex;
pub use duplex::ClientMode;
mod exchange;
mod file_flow;
mod link;
mod recovery;
#[cfg(test)]
mod tests;
mod transfer;
pub use batch::PreparingBatch;
pub use recovery::{Recovery, Retry};
const PIPE: &str = "mercury.file.v3/";
const SECOND: Duration = Duration::from_secs(1);

// Even an empty file needs Receiving, OpeningPipe, Streaming, Verifying
// and Saved. Keep room for one complete segmented grant, a resumed item and control updates
// without ever waiting for the host inside the session actor.
const EXCHANGE_UPDATES: usize = 5 * batch::MAX_ITEMS + 4;
const EXTRA_UPDATES: usize = 32;

#[derive(Clone)]
pub struct Config {
    pub platform: String,
    pub network: String,
    pub central: bool,
    pub nonce: [u8; 4],
    pub remote: Option<String>,
    pub inbox: PathBuf,
    pub kindle: bool,
    pub disrupted: bool,
}
pub enum Command {
    Batch(Vec<PathBuf>),
    Resume(Vec<PathBuf>, Retry),
    Preparing(PreparingBatch, Option<Retry>),
    BatchHandles(Vec<(String, File)>),
    File(PathBuf),
    Handle(String, File),
    PreparedKindle(book::PreparedKindle),
    Accept(String),
    Reject(String),
    Cancel,
    Pause(bool),
}
#[derive(Debug)]
pub enum Update {
    Waiting,
    /// Approval applies to this whole manifest, including a new suffix after resume.
    WaitingForBatch {
        count: usize,
        size: u64,
    },
    /// The next file is now covered by a grant. It has no receipt yet.
    BatchApproved,
    Offer(Offer),
    /// The names come from the validated manifest, in transfer order. The
    /// decision applies to summary.id, never to an individual preview item.
    BatchOffer {
        summary: Offer,
        names: Vec<String>,
        ids: Vec<String>,
    },
    /// A file already authorized by the accepted, ordered manifest.
    Receiving(Offer),
    /// Offer accepted. The pipe and any retained prefix must still be ready.
    OpeningPipe {
        id: String,
    },
    /// Emitted even if the payload is empty and produces no progress samples.
    Streaming {
        id: String,
        offset: u64,
    },
    Progress {
        id: String,
        bytes: u64,
        size: u64,
    },
    /// All bytes and EOF arrived. Local publication is still pending.
    Verifying {
        id: String,
    },
    /// Local FIN was sent. Only a validated reverse receipt can produce Sent.
    AwaitingReceipt {
        id: String,
    },
    Saved(PathBuf),
    Published(Publication),
    Sent(String),
    Error(String),
    TransferError(String),
    Closed,
}

impl Update {
    /// Observers interested only in decisions and results can skip these
    /// intermediate updates. Only Progress may be coalesced or dropped.
    pub fn is_activity(&self) -> bool {
        matches!(
            self,
            Self::Waiting
                | Self::WaitingForBatch { .. }
                | Self::BatchApproved
                | Self::OpeningPipe { .. }
                | Self::Streaming { .. }
                | Self::Progress { .. }
                | Self::Verifying { .. }
                | Self::AwaitingReceipt { .. }
        )
    }
}
// A new offer can already own the actor while the host is still displaying
// the previous transfer. Bind local cancellation to the observed exchange,
// including the gaps between items. This ID is private to the process.
fn exchange_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub struct Session {
    reverse: Option<Box<Session>>,
    temporary: bool,
    silence_expired: Arc<AtomicBool>,
    remote: String,
    commands: mpsc::Sender<(u64, Command)>,
    updates: mpsc::Receiver<(u64, Update)>,
    observed: Mutex<u64>,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
    retry: Arc<Mutex<Option<Retry>>>,
}
impl Config {
    pub fn kindle_route(&self) -> bool {
        self.kindle || self.platform == "kindle" || self.remote.as_deref() == Some("kindle")
    }

    fn idle_budget(&self) -> Duration {
        SECOND * if self.disrupted { 120 } else { 300 }
    }
}
impl Session {
    pub async fn start(peer: ConnectedPeer, config: Config) -> io::Result<Self> {
        Self::start_inner(peer, config, None, None).await
    }

    pub async fn start_with_destination(
        peer: ConnectedPeer,
        config: Config,
        destination: Arc<dyn ReceiveDestination>,
    ) -> io::Result<Self> {
        Self::start_inner(peer, config, Some(destination), None).await
    }

    /// Share one bounded recovery cache across connections of a single host.
    pub async fn start_recoverable(
        peer: ConnectedPeer,
        config: Config,
        destination: Option<Arc<dyn ReceiveDestination>>,
        recovery: Recovery,
    ) -> io::Result<Self> {
        Self::start_inner(peer, config, destination, Some(recovery)).await
    }

    pub fn take_retry(&self) -> Option<Retry> {
        self.retry.lock().unwrap().take()
    }

    async fn start_inner(
        peer: ConnectedPeer,
        config: Config,
        destination: Option<Arc<dyn ReceiveDestination>>,
        recovery: Option<Recovery>,
    ) -> io::Result<Self> {
        Self::open(peer, config, destination, recovery, None, None)
            .await?
            .ok_or_else(|| io::Error::other("unexpected forget"))
    }

    /// A confirmed removal returns None, before any transfer can be admitted.
    /// The host drains confirmed entries before opening its next discovery round.
    pub async fn start_managed(
        peer: ConnectedPeer,
        config: Config,
        destination: Option<Arc<dyn ReceiveDestination>>,
        recovery: Option<Recovery>,
        queue: &ForgetQueue,
    ) -> io::Result<Option<Self>> {
        if config.network != "auto" {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Self::open(peer, config, destination, recovery, Some(queue), None).await
    }

    /// Open independent sending and receiving actors over one authenticated connection.
    pub async fn start_client(
        peer: ConnectedPeer,
        config: Config,
        destination: Option<Arc<dyn ReceiveDestination>>,
        recovery: Recovery,
        queue: &ForgetQueue,
        mode: ClientMode,
    ) -> io::Result<Option<Self>> {
        if config.network != "auto" || config.kindle_route() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let ephemeral = mode.pairing && mode.invite;
        let queue = (!ephemeral).then_some(queue);
        Self::open(peer, config, destination, Some(recovery), queue, Some(mode)).await
    }
    pub fn closed(&self) -> bool {
        self.commands.is_closed()
    }
    pub fn temporary(&self) -> bool {
        self.temporary
    }
    pub fn take_receiver(&mut self) -> Option<Session> {
        self.reverse.take().map(|s| *s)
    }

    async fn open(
        peer: ConnectedPeer,
        config: Config,
        destination: Option<Arc<dyn ReceiveDestination>>,
        recovery: Option<Recovery>,
        queue: Option<&ForgetQueue>,
        mode: Option<ClientMode>,
    ) -> io::Result<Option<Self>> {
        let violations = Arc::default();
        let mut link = link::new(Arc::clone(&violations));
        let duplex = mode.is_some();
        let Some((remote, temporary)) =
            driver::authenticate(&mut link, &peer, &config, queue, mode).await?
        else {
            return Ok(None);
        };
        let mut config = config;
        config.remote = Some(remote.clone());
        let general = !config.kindle_route();
        let recovery = recovery.filter(|_| !temporary && general && config.network == "auto");
        if duplex && general {
            let (tx, rx) = duplex::route(peer.clone());
            let mut incoming = link::new(violations);
            incoming.handle(&link::Event::Authenticated);
            let mut session = Self::actor(
                peer.clone(),
                config.clone(),
                None,
                recovery.clone(),
                link,
                Some(tx),
                temporary,
            );
            session.reverse = Some(Box::new(Self::actor(
                peer,
                config,
                destination,
                recovery,
                incoming,
                Some(rx),
                temporary,
            )));
            Ok(Some(session))
        } else {
            Ok(Some(Self::actor(
                peer,
                config,
                destination,
                recovery,
                link,
                None,
                false,
            )))
        }
    }

    fn actor(
        peer: ConnectedPeer,
        config: Config,
        destination: Option<Arc<dyn ReceiveDestination>>,
        recovery: Option<Recovery>,
        link: link::Machine,
        events: Option<duplex::Events>,
        temporary: bool,
    ) -> Self {
        let remote = config.remote.clone().unwrap();
        let (commands, rx) = mpsc::channel(32);
        let (tx, updates) = mpsc::channel(EXCHANGE_UPDATES + EXTRA_UPDATES);
        let (stop, stopping) = watch::channel(false);

        let retry = Arc::default();
        let (progress_tx, progress_rx) = watch::channel(None);
        let silence_expired = Arc::default();
        let app = Arc::new(App {
            silence_expired: Arc::clone(&silence_expired),
            peer,
            paused: watch::channel([false; 2]).0,
            trees: recovery.as_ref().map(|r| r.1.session()).unwrap_or_default(),
            c: config,
            destination,
            tx,
            exchange: AtomicU64::new(0),
            progress_tx,
            recovery,
            retry: Arc::clone(&retry),
        });
        let task =
            tokio::spawn(driver::Driver::new(app, link).run(rx, stopping, progress_rx, events));
        Self {
            reverse: None,
            temporary,
            silence_expired,
            remote,
            commands,
            updates,
            observed: Mutex::new(0),
            stop,
            task: Some(task),
            retry,
        }
    }
    /// True only when the inbound activity deadline ended this session.
    pub fn silence_expired(&self) -> bool {
        self.silence_expired.load(Ordering::Relaxed)
    }
    pub fn remote(&self) -> &str {
        &self.remote
    }
    pub fn command(&self, command: Command) -> io::Result<()> {
        let mut observed = self.observed.lock().unwrap();
        let starts = !matches!(
            command,
            Command::Accept(_) | Command::Reject(_) | Command::Cancel | Command::Pause(_)
        );
        let id = if starts { exchange_id() } else { *observed };
        self.commands
            .try_send((id, command))
            .map_err(|_| io::Error::other("busy"))?;
        // A sender can cancel even before preflight produces Waiting.
        if starts {
            *observed = id;
        }
        Ok(())
    }
    pub async fn next(&mut self) -> Option<Update> {
        let (id, update) = self.updates.recv().await?;
        if matches!(
            update,
            Update::Offer(_)
                | Update::BatchOffer { .. }
                | Update::Waiting
                | Update::WaitingForBatch { .. }
        ) || matches!(&update, Update::Error(reason) if reason == "busy")
        {
            *self.observed.get_mut().unwrap() = id;
        }
        Some(update)
    }
    pub async fn shutdown(mut self) {
        self.stop.send_replace(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

async fn rpc(peer: &ConnectedPeer, req: Value, seconds: u32) -> Result<Value> {
    let data = wire::bytes(&req)?;
    let raw = peer
        .with_default_timeout(seconds * SECOND, peer.call(data))
        .await
        .map_err(|_| "expired")?
        .map_err(|_| "io")?;
    wire::response(&raw, &req)
}
async fn reply(call: IncomingCall, v: Value) {
    let _ = timeout(5 * SECOND, call.reply(v.to_string().into_bytes())).await;
}
// Storage preparation and the decision share one deadline inside the caller's
// 70-second RPC budget, even when a platform check runs on a blocking thread.
async fn prepare_until<T: Send + 'static>(
    until: Instant,
    prepare: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    if Instant::now() >= until {
        return Err("expired");
    }
    tokio::time::timeout_at(until, tokio::task::spawn_blocking(prepare))
        .await
        .map_err(|_| "expired")?
        .map_err(|_| "io")?
}

fn roles(c: &Config, remote: &str) -> bool {
    let (a, b) = if c.central {
        (c.platform.as_str(), remote)
    } else {
        (remote, c.platform.as_str())
    };
    matches!(
        (a, b, c.network.as_str()),
        ("kindle", "android" | "windows", "lan" | "p2p")
            | ("windows", "windows", "lan" | "p2p")
            | ("android", "windows", "lan")
            | ("windows", "android", "p2p")
    )
}
// A reply is only queued when the SDK returns. Before closing a control-only
// connection, let the peer signal that it has read our reply. Both sides send
// idle after validation, so either can close once the other's idle arrives.
// This best-effort drain never authorizes a transfer or changes a decision.
async fn drain_replies(peer: &ConnectedPeer) {
    let _ = timeout(SECOND, async {
        if peer
            .notify(br#"{"v":3,"op":"idle"}"#.to_vec())
            .await
            .is_ok()
        {
            let _ = peer.next_event().await;
        }
    })
    .await;
}

// SDK nearby authenticates the discovery-round binding before this exchange.
// Both peers issue a call and service the reciprocal call concurrently. Neither
// app needs the transport role, the initial carrier or a fabricated BLE nonce.
async fn nearby_hello(
    peer: &ConnectedPeer,
    c: &Config,
    queue: Option<&ForgetQueue>,
    mode: Option<ClientMode>,
) -> Result<Option<(String, bool)>> {
    let claims = |v: &Value| -> Result<String> {
        let platform = wire::field(v, "platform")?;
        if v["network"] != "auto"
            || c.remote
                .as_deref()
                .is_some_and(|expected| platform != expected)
            || (c.platform == "kindle" && platform == "kindle")
        {
            return Err("mismatch");
        }
        Ok(platform.to_owned())
    };
    // Only the SDK-authenticated identity can be removed. No peer identifier
    // received over discovery or supplied in a control payload is trusted.
    let pin = peer.peer_id();
    let local = queue.filter(|q| q.pending(pin)).map(|_| wire::hex_id());
    let mut request = json!({"v":3,"op":"mercury.hello","platform":c.platform,"network":"auto"});
    let invite = mode.as_ref().is_some_and(|m| m.invite);
    let pairing = mode.as_ref().is_some_and(|m| m.pairing);
    if invite {
        request["op"] = "mercury.invite".into();
    }
    if let Some(id) = &local {
        request["op"] = "mercury.forget".into();
        request["id"] = id.as_str().into();
    }
    let incoming = async {
        let Event::Call(call) = peer.next_event().await.ok_or("io")? else {
            return Err("bad_request");
        };
        let parsed = wire::parse(call.payload());
        let reply_id = parsed
            .as_ref()
            .ok()
            .filter(|v| v["op"] == "mercury.forget")
            .and_then(|v| v["id"].as_str())
            .unwrap_or_default();
        let advertised = parsed.as_ref().map_err(|e| *e).and_then(|v| {
            wire::request(v)?;
            let platform = claims(v)?;
            let removal = match wire::field(v, "op")? {
                "mercury.hello" | "mercury.invite" => None,
                "mercury.forget" => {
                    let id = wire::field(v, "id")?.to_owned();
                    queue.ok_or("mismatch")?.prepare(pin).map_err(|_| "io")?;
                    Some(id)
                }
                _ => return Err("mismatch"),
            };
            Ok((platform, removal, v["op"] == "mercury.invite"))
        });
        let advertised = match (advertised, mode) {
            (Ok((platform, _, true)), Some(m)) if local.is_none() && platform != "kindle" => {
                if m.invite
                    || tokio::task::spawn_blocking(m.confirm)
                        .await
                        .unwrap_or_default()
                {
                    Ok((platform, None, true))
                } else {
                    Err("rejected")
                }
            }
            (Ok((_, _, true)), _) => Err("rejected"),
            (answer, _) => answer,
        };
        let reply_data = match &advertised {
            Ok((_, Some(id), _)) => {
                json!({"v":3,"ok":true,"platform":c.platform,"network":"auto","id":id})
            }
            Ok((_, None, _)) => json!({"v":3,"ok":true,"platform":c.platform,"network":"auto"}),
            Err(reason) => wire::fail(reply_id, reason),
        };
        call.reply(wire::bytes(&reply_data)?)
            .await
            .map_err(|_| "io")?;
        advertised
    };
    let (answer, (remote, received, invited)) =
        tokio::try_join!(rpc(peer, request, if invite { 70 } else { 5 }), incoming)?;
    if claims(&answer)? != remote {
        return Err("mismatch");
    }
    // Simultaneous requests pick the same nonce on both endpoints. Neither
    // proceeds on an old client's generic hello, a stale ACK or a lost request.
    if let Some(id) = local.into_iter().chain(received).min() {
        let queue = queue.ok_or("mismatch")?;
        let commit = json!({"v":3,"op":"mercury.forget.commit","id":id});
        let receive = async {
            let Some(Event::Call(call)) = peer.next_event().await else {
                return Err("bad_request");
            };
            let parsed = wire::parse(call.payload());
            let result = parsed.as_ref().map_err(|e| *e).and_then(|v| {
                wire::request(v)?;
                (v == &commit).then_some(()).ok_or("mismatch")
            });
            let response = match result {
                Ok(()) => wire::ok(&id),
                Err(reason) => wire::fail(
                    parsed
                        .as_ref()
                        .ok()
                        .and_then(|v| v["id"].as_str())
                        .unwrap_or_default(),
                    reason,
                ),
            };
            call.reply(wire::bytes(&response)?)
                .await
                .map_err(|_| "io")?;
            result
        };
        tokio::try_join!(rpc(peer, commit.clone(), 5), receive)?;
        queue.confirm(pin).map_err(|_| "io")?;
        drain_replies(peer).await;
        return Ok(None);
    }
    let temporary = invite || invited;
    // Kindle keeps the initial session open for transfers, as do invitations.
    // Never consume an early file offer on a session that will stay open.
    if pairing && !temporary && remote != "kindle" {
        drain_replies(peer).await;
    }
    Ok(Some((remote, temporary)))
}

async fn hello(peer: &ConnectedPeer, c: &Config) -> Result<String> {
    let nonce = hex::encode(c.nonce);
    if c.central {
        let v = rpc(
            peer,
            json!({"v":3,"op":"mercury.hello","platform":c.platform,"network":c.network,"seen":nonce}),
            5,
        )
        .await?;
        let remote = wire::field(&v, "platform")?;
        if v["network"] != c.network || Some(remote) != c.remote.as_deref() || !roles(c, remote) {
            return Err("mismatch");
        }
        Ok(remote.into())
    } else {
        let Some(Event::Call(call)) = peer.next_event().await else {
            return Err("bad_request");
        };
        let remote = wire::parse(call.payload()).and_then(|v| {
            wire::request(&v)?;
            let r = wire::field(&v, "platform")?;
            if v["op"] != "mercury.hello"
                || v["network"] != c.network
                || v["seen"] != nonce
                || !roles(c, r)
            {
                return Err("mismatch");
            }
            Ok(r.to_string())
        });
        reply(
            call,
            match remote.as_ref() {
                Ok(_) => json!({"v":3,"ok":true,"platform":c.platform,"network":c.network}),
                Err(e) => wire::fail("", e),
            },
        )
        .await;
        remote
    }
}

struct Record {
    id: String,
    status: Value,
    when: Instant,
}
#[derive(Default)]
struct History(VecDeque<Record>);

fn terminal(o: &Offer, result: Result<()>) -> Value {
    match result {
        Ok(()) => {
            json!({"v":3,"ok":true,"id":o.id,"state":"saved","size":o.size,"sha256":o.sha256})
        }
        Err("cancelled") => json!({"v":3,"ok":true,"id":o.id,"state":"cancelled"}),
        Err(e) => json!({"v":3,"ok":true,"id":o.id,"state":"failed","error":e}),
    }
}
impl History {
    fn record(&mut self, id: &str, status: Value) {
        if let Some(index) = self.0.iter().position(|record| record.id == id) {
            self.0.remove(index);
        }
        self.0.push_back(Record {
            id: id.into(),
            status,
            when: Instant::now(),
        });
        if self.0.len() > 128 {
            self.0.pop_front();
        }
    }
    fn find(&mut self, id: &str) -> Option<&Record> {
        while self
            .0
            .front()
            .is_some_and(|r| r.when.elapsed() > 600 * SECOND)
        {
            self.0.pop_front();
        }
        self.0.iter().find(|r| r.id == id)
    }
}

struct App {
    paused: watch::Sender<[bool; 2]>,
    trees: storage::Trees,
    silence_expired: Arc<AtomicBool>,
    peer: ConnectedPeer,
    c: Config,
    destination: Option<Arc<dyn ReceiveDestination>>,
    tx: mpsc::Sender<(u64, Update)>,
    exchange: AtomicU64,
    progress_tx: watch::Sender<Option<(String, u64)>>,
    recovery: Option<Recovery>,
    retry: Arc<Mutex<Option<Retry>>>,
}
impl App {
    // Progress is lossy. Leave room for acknowledgements, errors and
    // cancellation even when a consumer sleeps during a long transfer.
    fn progress(&self, event: Update) {
        if let Ok(slot) = self.tx.try_reserve()
            && self.tx.capacity() >= EXCHANGE_UPDATES
        {
            slot.send((self.exchange.load(Ordering::Relaxed), event));
        }
    }
    fn update(&self, u: Update) {
        if self
            .tx
            .try_send((self.exchange.load(Ordering::Relaxed), u))
            .is_err()
        {
            self.peer.close();
        }
    }
    fn error(&self, e: &str) {
        self.update(Update::Error(e.into()))
    }

    // At most one notification in flight and one replaceable sample. Control
    // stream backpressure must never stall the disk/data-pipe pipeline.
    async fn send_progress(&self, mut samples: watch::Receiver<Option<(String, u64)>>) {
        while samples.changed().await.is_ok() {
            let Some((id, bytes)) = samples.borrow_and_update().clone() else {
                continue;
            };
            let message = json!({"v":3,"op":"file.progress","id":id,"bytes":bytes});
            let _ = timeout(SECOND, self.peer.notify(message.to_string().into_bytes())).await;
        }
    }
}
