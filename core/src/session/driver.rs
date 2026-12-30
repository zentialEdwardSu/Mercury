//! One task serializes protocol events. Long-lived effects stay pinned across
//! select iterations. No shared protocol mutex, polling tick or sleep-to-ready.
use super::*;
use batch_flow::State as Batch;
use exchange::{Done, Exchange};
use file_flow::{OnLoss, State as FileState};
use link::{Event as L, State as Link};

const KEEPALIVE: Duration = Duration::from_secs(10);

// Both auto endpoints already send idle notifications. Observe inbound
// traffic separately from the session idle timer and the per-I/O budgets.
#[derive(Default)]
struct PeerSilence(Option<Instant>);

impl PeerSilence {
    fn monitor(&mut self, active: bool) {
        if active {
            self.0.get_or_insert_with(|| Instant::now() + KEEPALIVE * 3);
        } else {
            self.0 = None;
        }
    }

    fn received(&mut self) {
        if let Some(until) = &mut self.0 {
            *until = Instant::now() + KEEPALIVE * 3;
        }
    }

    async fn expired(&self, peer: Option<&ConnectedPeer>) {
        match (self.0, peer) {
            (Some(at), Some(peer)) => {
                let remaining = at.saturating_duration_since(Instant::now());
                let _ = peer
                    .with_default_timeout(remaining, std::future::pending::<()>())
                    .await;
            }
            (Some(at), None) => tokio::time::sleep_until(at).await,
            (None, _) => std::future::pending().await,
        }
    }
}

pub(super) async fn authenticate(
    link: &mut link::Machine,
    peer: &ConnectedPeer,
    c: &Config,
    queue: Option<&ForgetQueue>,
    mode: Option<ClientMode>,
) -> io::Result<Option<(String, bool)>> {
    let Link::Authenticating {} = link.state() else {
        return Err(io::Error::other("busy"));
    };
    let budget = if mode.is_some() { 72 } else { 5 };
    let handshake = async {
        if c.network == "auto" {
            nearby_hello(peer, c, queue, mode).await
        } else {
            hello(peer, c).await.map(|r| Some((r, false)))
        }
    };
    let result = timeout(budget * SECOND, handshake)
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))
        .and_then(|value| value.map_err(handshake_error));
    link.handle(if result.is_ok() {
        &L::Authenticated
    } else {
        &L::Stop
    });
    if matches!(link.state(), Link::Closing {}) {
        peer.close();
        link.handle(&L::Drained);
    }
    result
}

fn handshake_error(reason: &'static str) -> io::Error {
    use io::ErrorKind;
    let kind = match reason {
        "version" => ErrorKind::Unsupported,
        "rejected" => ErrorKind::ConnectionRefused,
        "expired" => ErrorKind::TimedOut,
        "bad_request" | "mismatch" => ErrorKind::InvalidData,
        "io" => ErrorKind::ConnectionAborted,
        _ => ErrorKind::Other,
    };
    io::Error::new(kind, reason)
}

pub(super) struct Driver {
    pub app: Arc<App>,
    pub jobs: JoinSet<()>,
    pub history: History,
    link: link::Machine,
    active: Option<Exchange>,
    parts: Option<(String, String, Instant)>,
}

impl Driver {
    pub fn new(app: Arc<App>, link: link::Machine) -> Self {
        Self {
            app,
            link,
            jobs: JoinSet::new(),
            active: None,
            parts: None,
            history: History::default(),
        }
    }

    pub fn network_failure(&self) -> &'static str {
        if self.app.recovery.is_some() {
            "interrupted"
        } else {
            "expired"
        }
    }

    pub fn reply(&mut self, call: IncomingCall, response: Value) {
        self.jobs.spawn(reply(call, response));
    }

    fn ready(&self) -> bool {
        matches!(self.link.state(), Link::Ready {}) && self.app.tx.capacity() >= EXCHANGE_UPDATES
    }

    fn begin(&mut self, id: u64, exchange: Exchange) {
        debug_assert!(self.ready() && self.active.is_none());
        self.link.handle(&L::Begin);
        self.app.paused.send_replace([false; 2]);
        self.app.exchange.store(id, Ordering::Relaxed);
        self.active = Some(exchange);
    }

    // A child and its parent advance in the same turn. A following command
    // always sees either a fully installed next effect or a released session.
    fn advance(&mut self, act: impl FnOnce(&mut Exchange, &mut Self)) {
        let mut exchange = self.active.take().expect("active exchange");
        act(&mut exchange, self);
        // A lost link or an indeterminate commit cannot accept another
        // command while the socket is closing, even in the same select turn.
        if matches!(
            exchange.batch.state(),
            Batch::Interrupted {}
                | Batch::Failed {
                    reason: "outcome_unknown"
                }
        ) {
            self.link.handle(&L::Stop);
        } else if exchange.done() {
            self.link.handle(&L::Finished);
        } else {
            debug_assert!(exchange.pending.is_some());
            self.active = Some(exchange);
        }
    }

    async fn pending(active: &mut Option<Exchange>) -> Result<Done> {
        match active.as_mut().and_then(|s| s.pending.as_mut()) {
            Some(effect) => effect.await,
            None => std::future::pending().await,
        }
    }

    pub async fn run(
        mut self,
        mut rx: mpsc::Receiver<(u64, Command)>,
        mut stop: watch::Receiver<bool>,
        samples: watch::Receiver<Option<(String, u64)>>,
        mut events: Option<duplex::Events>,
    ) {
        let app = self.app.clone();
        let mut idle_deadline = None;
        let idle_limit = (events.is_none() && (!app.c.kindle_route() || app.c.disrupted))
            .then_some(app.c.idle_budget());
        let keepalive = events
            .as_ref()
            .map_or(app.c.central || app.c.network == "auto", |e| e.sending);
        let mut keep = tokio::time::interval_at(Instant::now() + KEEPALIVE, KEEPALIVE);
        let mut silence = PeerSilence::default();
        let mut inbound = samples.clone();
        keep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let progress = app.send_progress(samples);
        tokio::pin!(progress);

        loop {
            match self.link.state() {
                Link::Ready {} => {
                    if let Some(limit) = idle_limit {
                        idle_deadline.get_or_insert_with(|| Instant::now() + limit);
                    }
                }
                Link::Exchanging {} => idle_deadline = None,
                Link::Recovering {} => {
                    // A saved receipt or a confirmed prefix may outlive the socket.
                    tokio::select! {
                        _ = stop.changed() => self.link.handle(&L::Stop),
                        done = Self::pending(&mut self.active) => {
                            self.advance(|s,x| s.complete(x, done));
                            if let Some(s) = &self.active && s.file.state().on_loss() != OnLoss::FinishPublication {
                                self.advance(|s,x| s.fail(x,"io"));
                                self.link.handle(&L::Stop);
                            }
                        }
                    }
                    continue;
                }
                Link::Closing {} => {
                    app.peer.close();
                    while self.active.is_some() {
                        self.advance(|s, x| {
                            s.cancel(x);
                        });
                        if self.active.is_some() {
                            let done = Self::pending(&mut self.active).await;
                            self.advance(|s, x| s.complete(x, done));
                        }
                    }
                    while self.jobs.join_next().await.is_some() {}
                    self.link.handle(&L::Drained);
                    continue;
                }
                Link::Closed {} => {
                    app.update(Update::Closed);
                    break;
                }
                Link::Authenticating {} => unreachable!(),
            }

            // Explicit routes can have a single keepalive sender. Limit this
            // deadline to streaming on routes with bidirectional heartbeats.
            let monitor = app.c.network == "auto"
                && !app.c.kindle_route()
                && self.active.as_ref().is_some_and(|s| {
                    matches!(
                        s.file.state(),
                        FileState::Sending {} | FileState::Finishing {} | FileState::Receiving {}
                    )
                });
            silence.monitor(monitor || events.is_some());
            tokio::select! {
                _ = stop.changed() => self.link.handle(&L::Stop),
                _ = inbound.changed(), if monitor => silence.received(),
                _ = silence.expired(Some(&app.peer)) => {
                    app.silence_expired.store(true, Ordering::Relaxed);
                    self.disconnected();
                },
                _ = &mut progress => self.link.handle(&L::Stop),
                Some(result) = self.jobs.join_next(), if !self.jobs.is_empty() => {
                    if result.is_err() { self.link.handle(&L::Stop); }
                }
                done = Self::pending(&mut self.active) => {
                    self.advance(|s,x| s.complete(x, done));
                }
                _ = async {
                    match idle_deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    app.error("idle_timeout");
                    self.link.handle(&L::IdleExpired);
                }
                _ = keep.tick(), if keepalive => {
                    let p = app.peer.clone();
                    self.jobs.spawn(async move {
                        let idle = br#"{"v":3,"op":"idle"}"#.to_vec();
                        let _ = p.with_default_timeout(5 * SECOND, p.notify(idle)).await;
                    });
                }
                cmd = rx.recv() => {
                    let Some((id, cmd)) = cmd else { self.link.handle(&L::Stop); continue };
                    idle_deadline = None;
                    if let Err(e) = self.command(id, cmd) {
                        app.error(e);
                    }
                }
                event = duplex::next(&mut events,&app.peer) => {
                    silence.received();
                    let Some(event) = event else { self.disconnected(); continue; };
                    if self.jobs.len() > 32 { self.link.handle(&L::Stop); continue; }
                    match event {
                        Event::Call(call) => {
                            idle_deadline = None;
                            self.dispatch(call);
                        }
                        Event::Pipe(pipe) => self.pipe(pipe),
                        Event::Notification(b) => {
                            if self.notice(&b).is_err() { self.link.handle(&L::Violation); }
                        }
                    }
                }
            }
        }
    }

    fn disconnected(&mut self) {
        let Some(exchange) = &self.active else {
            self.link.handle(&L::Lost { recoverable: false });
            return;
        };
        let file = *exchange.file.state();
        let action = match file.on_loss() {
            OnLoss::FinishPublication => OnLoss::FinishPublication,
            action if self.app.recovery.is_some() => action,
            _ => OnLoss::Cancel,
        };
        self.link.handle(&L::Lost {
            recoverable: action != OnLoss::Cancel,
        });
        match action {
            OnLoss::Interrupt => self.advance(|s, x| s.fail(x, "interrupted")),
            OnLoss::FlushPrefix => self.advance(|s, _| s.flush_prefix()),
            OnLoss::FinishPublication => {}
            // Loss before a decision is an I/O error. After sending FIN the
            // remote may already have saved the file. Neither is a user cancel.
            OnLoss::Cancel => {
                let reason = if file.may_have_saved() {
                    "outcome_unknown"
                } else {
                    "io"
                };
                self.advance(|s, x| s.fail(x, reason));
            }
        }
    }

    fn command(&mut self, observed: u64, cmd: Command) -> Result<()> {
        match cmd {
            Command::Accept(ref id) | Command::Reject(ref id) => {
                // Repeated UI responses or a response racing the timeout
                // cannot revoke a decision or fail the following item.
                if self.history.find(id).is_some() {
                    return Ok(());
                }
                let Some(s) = self.active.as_ref().filter(|s| s.id() == id && !s.sender()) else {
                    return Err("unknown_id");
                };
                if s.awaiting_approval() {
                    self.advance(|s, x| s.decide(x, matches!(cmd, Command::Accept(_))));
                }
            }
            Command::Pause(paused) => {
                if let Some(s) = &self.active
                    && observed == self.app.exchange.load(Ordering::Relaxed)
                    && matches!(
                        s.file.state(),
                        FileState::Sending {} | FileState::Receiving {}
                    )
                {
                    self.app.paused.send_modify(|bits| bits[0] = paused);
                    let peer = self.app.peer.clone();
                    let message = json!({"v":3,"op":"file.pause","id":s.id(),"sender":s.sender(),"paused":paused});
                    self.jobs.spawn(async move {
                        if !matches!(
                            timeout(5 * SECOND, peer.notify(message.to_string().into_bytes()))
                                .await,
                            Ok(Ok(_))
                        ) {
                            peer.close();
                        }
                    });
                }
            }
            Command::Cancel => {
                // A terminal update may already be queued for the caller.
                // A late local cancel must not overwrite it with unknown_id.
                let Some(s) = self.active.as_ref() else {
                    return Ok(());
                };
                if observed != self.app.exchange.load(Ordering::Relaxed)
                    || matches!(s.file.state(), FileState::Cancelling {})
                    || matches!(s.batch.state(), Batch::Reconciling { .. })
                {
                    return Ok(());
                }
                let notify = !s.sender();
                let id = s.id().to_owned();
                self.advance(|s, x| {
                    if s.cancel(x) && notify {
                        let peer = x.app.peer.clone();
                        x.jobs.spawn(async move {
                            let _ =
                                rpc(&peer, json!({"v":3,"op":"file.withdraw","id":id}), 5).await;
                        });
                    }
                });
            }
            cmd => {
                if !self.ready() {
                    return Err("busy");
                }
                self.begin(observed, Exchange::outgoing());
                self.advance(|s, x| s.send(x, cmd));
            }
        }
        Ok(())
    }

    fn pipe(&mut self, pipe: IncomingPipe) {
        if self.active.as_ref().is_some_and(|s| {
            matches!(s.file.state(), FileState::WaitingForPipe {})
                && pipe.name().strip_prefix(PIPE) == Some(s.id())
        }) {
            self.advance(|s, x| s.pipe(x, pipe));
        } else {
            self.jobs.spawn(async move {
                let _ = timeout(5 * SECOND, pipe.reject(1, "unknown_id".into())).await;
            });
        }
    }

    fn dispatch(&mut self, call: IncomingCall) {
        let raw = wire::parse(call.payload());
        let id = raw
            .as_ref()
            .ok()
            .and_then(|v| v["id"].as_str())
            .unwrap_or_default()
            .to_owned();
        let request = raw.and_then(|v| {
            wire::request(&v)?;
            Ok(v)
        });
        let response = match request {
            Ok(v) => match v["op"].as_str().unwrap() {
                "file.cancel" | "file.withdraw"
                    if self.active.as_ref().is_some_and(|s| s.can_cancel(&id)) =>
                {
                    self.advance(|s, x| s.cancel_remote(x, call, &id));
                    return;
                }
                "file.cancel" | "file.withdraw" => self.terminal_status(&id),
                "file.status" => self.status(&id),
                "batch.part" => match self.append_part(
                    &id,
                    v["offset"].as_u64().unwrap(),
                    v["part"].as_str().unwrap(),
                ) {
                    Ok(()) => wire::ok(&id),
                    Err(e) => wire::fail(&id, e),
                },
                "batch.offer" => match self.manifest(&v, &id) {
                    Ok(summary) => {
                        self.advance(|s, x| s.manifest(x, call, summary));
                        return;
                    }
                    Err(e) => wire::fail(&id, e),
                },
                "file.offer" | "file.resume" => {
                    let resume = v["op"] == "file.resume";
                    let o = Offer {
                        id: id.clone(),
                        name: v["name"].as_str().unwrap().into(),
                        kind: v["kind"].as_str().unwrap().into(),
                        size: v["size"].as_u64().unwrap(),
                        sha256: v["sha256"].as_str().unwrap().into(),
                    };
                    match self.admit(&o, resume) {
                        Ok(Admission::Receive(part)) => {
                            self.advance(|s, x| s.offer(x, call, o, part));
                            return;
                        }
                        Ok(Admission::Saved) => terminal(&o, Ok(())),
                        Err(e) => wire::fail(&id, e),
                    }
                }
                _ => {
                    self.link.handle(&L::Violation);
                    wire::fail(&id, wire::BAD)
                }
            },
            Err(e) => {
                self.link.handle(&L::Violation);
                wire::fail(&id, e)
            }
        };
        self.reply(call, response);
    }

    fn append_part(&mut self, id: &str, offset: u64, part: &str) -> Result<()> {
        if self.app.c.kindle_route() {
            return Err(book::UNSUPPORTED);
        }
        if self
            .parts
            .as_ref()
            .is_some_and(|(_, _, start)| start.elapsed() >= 120 * SECOND)
        {
            self.parts = None;
        }
        if !self.ready() || self.history.find(id).is_some() {
            return Err("conflict");
        }
        if offset == 0 && self.parts.is_none() {
            self.parts = Some((id.into(), String::new(), Instant::now()));
        }
        let (token, buf, _) = self.parts.as_mut().ok_or("conflict")?;
        if token != id || offset != buf.len() as u64 || buf.len() + part.len() > batch::MAX_MANIFEST
        {
            return Err("conflict");
        }
        buf.push_str(part);
        Ok(())
    }

    fn manifest(&mut self, request: &Value, id: &str) -> Result<Offer> {
        if !self.ready() {
            return Err("busy");
        }
        let mut text = String::new();
        if self.parts.as_ref().is_some_and(|(prior, _, _)| prior == id)
            && let Some((_, chunks, started)) = self.parts.take()
        {
            if started.elapsed() >= 120 * SECOND {
                return Err("expired");
            }
            text = chunks;
        }
        text.push_str(request["manifest"].as_str().unwrap());
        if text.len() > batch::MAX_MANIFEST {
            return Err("too_large");
        }
        let (files, total) = batch::manifest(&text, id, self.app.c.kindle_route())?;
        if self.history.find(id).is_some()
            || files.iter().any(|o| self.history.find(&o.id).is_some())
        {
            return Err("conflict");
        }
        let summary = Offer {
            id: id.into(),
            name: match files.len() {
                1 => files[0].name.clone(),
                n => format!("{n} files"),
            },
            kind: "batch".into(),
            sha256: String::new(),
            size: total,
        };
        self.begin(exchange_id(), Exchange::incoming(id.into(), files));
        Ok(summary)
    }

    fn admit(&mut self, o: &Offer, resume: bool) -> Result<Admission> {
        // A granted manifest was already checked against both the route and
        // the ledger. Every well-formed file offer must consume or revoke it.
        if !resume
            && let Some(grant) = self.active.as_ref()
            && matches!(grant.batch.state(), Batch::Approved {})
        {
            if grant.grant_expired() {
                self.advance(|s, x| s.fail(x, "expired"));
                return Err("expired");
            }
            return Ok(Admission::Receive(None));
        }
        if self.history.find(&o.id).is_some() {
            return Err("conflict");
        }
        book::check_offer(&o.name, &o.kind, o.size, self.app.c.kindle_route())?;
        if let Some(s) = &self.active {
            if s.id() == o.id {
                return Err(if s.item.as_ref() == Some(o) {
                    "busy"
                } else {
                    "conflict"
                });
            }
            return Err("busy");
        }
        if !self.ready() {
            return Err("busy");
        }
        let part = if resume {
            let cache = self.app.recovery.as_ref().ok_or("unknown_id")?;
            let Some(part) = cache.claim(&self.app, o)? else {
                return Ok(Admission::Saved);
            };
            Some(part)
        } else {
            None
        };
        self.begin(
            exchange_id(),
            Exchange::incoming(o.id.clone(), VecDeque::new()),
        );
        Ok(Admission::Receive(part))
    }

    fn status(&mut self, id: &str) -> Value {
        if let Some(s) = self.active.as_ref().filter(|s| {
            s.id() == id && !s.sender() && !matches!(s.batch.state(), Batch::Approved {})
        }) {
            let state = match s.file.state() {
                FileState::Verifying {} => "verifying",
                FileState::Cancelling {} => "cancelled",
                _ => "receiving",
            };
            return json!({"v":3,"ok":true,"id":id,"state":state});
        }
        self.terminal_status(id)
    }

    fn terminal_status(&mut self, id: &str) -> Value {
        self.history
            .find(id)
            .filter(|r| r.status.get("state").is_some())
            .map(|r| r.status.clone())
            .unwrap_or_else(|| wire::fail(id, "unknown_id"))
    }

    fn notice(&mut self, raw: &[u8]) -> Result<()> {
        let v = wire::parse(raw)?;
        wire::request(&v)?;
        match wire::field(&v, "op")? {
            "idle" if !self.app.c.central || self.app.c.network == "auto" => Ok(()),
            "file.pause" => {
                if let Some(s) = &self.active
                    && v["id"] == s.id()
                    && v["sender"] != s.sender()
                {
                    self.app
                        .paused
                        .send_modify(|bits| bits[1] = v["paused"] == true);
                }
                Ok(())
            }
            "file.progress" => {
                if let Some(s) = &mut self.active
                    && matches!(s.file.state(), FileState::Sending {})
                    && let Some(o) = &s.item
                    && v["id"] == o.id
                {
                    let bytes = v["bytes"].as_u64().unwrap();
                    if bytes < s.bytes || bytes > o.size {
                        return Err("length");
                    }
                    s.bytes = bytes;
                    self.app.progress(Update::Progress {
                        id: o.id.clone(),
                        bytes,
                        size: o.size,
                    });
                }
                Ok(())
            }
            _ => Err("bad_request"),
        }
    }
}

enum Admission {
    Receive(Option<recovery::Partial>),
    Saved,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn silence_tracks_only_inbound_activity_during_streaming() {
        let mut timer = PeerSilence::default();
        timer.monitor(true);
        tokio::time::advance(KEEPALIVE * 2).await;
        timer.received();
        let last = Instant::now();
        tokio::time::advance(KEEPALIVE).await;
        // A local write or another select iteration cannot renew the deadline.
        timer.monitor(true);
        timer.expired(None).await;
        assert_eq!(Instant::now() - last, KEEPALIVE * 3);
        timer.monitor(false);
        timer.received();
        assert!(timeout(KEEPALIVE * 4, timer.expired(None)).await.is_err());
        let resumed = Instant::now();
        timer.monitor(true);
        timer.expired(None).await;
        assert_eq!(Instant::now() - resumed, KEEPALIVE * 3);
    }
}
