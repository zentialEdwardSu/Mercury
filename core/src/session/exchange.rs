//! The session actor is the only writer. A transition selects one pending
//! effect. Replacing that effect drops its future, so a cancelled I/O result
//! can never advance a later item. Control replies run independently.
use super::*;
use batch_flow::{Event as B, State as Batch};
use driver::Driver;
use file_flow::{Event as F, State as FileState};
use peer_runtime::Pipe;
use recovery::Partial;
use std::pin::Pin;
use transfer::Source;

pub(super) type Pending = Pin<Box<dyn Future<Output = Result<Done>> + Send>>;

pub(super) enum Done {
    Prepared(batch::Prepared, bool),
    Granted,
    Space,
    Reconciled(&'static str),
    Accepted(Option<Value>),
    Opened(Box<Source>),
    PayloadWritten(Pipe),
    Sent(Pipe),
    Receipt,
    Staged(Box<(Partial, File)>),
    Connected(Pipe),
    Received(Box<(Partial, Pipe, Result<()>)>),
    Published(SavedDestination),
}

pub(super) struct Exchange {
    pub batch: batch_flow::Machine,
    pub file: file_flow::Machine,
    pub pending: Option<Pending>,
    pub item: Option<Offer>,
    pub commit: Commit,
    pub bytes: u64,
    batch_id: String,
    queue: Queue,
    // Inbound handles live here only while waiting for an external event.
    response: Option<IncomingCall>,
    part: Option<Partial>,
    resuming: bool,
    handle: Option<File>,
    receipt_pipe: Option<Pipe>,
    cancel_replies: Vec<IncomingCall>,
    stop_read: Option<tokio::sync::oneshot::Sender<()>>,
    link_lost: Option<tokio::sync::oneshot::Sender<()>>,
    started: Instant,
    pipe_deadline: Option<Instant>,
}

enum Queue {
    Send(batch::Prepared),
    Receive(VecDeque<Offer>),
}

impl Exchange {
    fn new(batch_id: String, queue: Queue) -> Self {
        Self {
            batch: batch_flow::new(),
            file: file_flow::new(),
            pending: None,
            item: None,
            commit: Commit::default(),
            bytes: 0,
            batch_id,
            queue,
            response: None,
            part: None,
            resuming: false,
            handle: None,
            receipt_pipe: None,
            cancel_replies: Vec::new(),
            stop_read: None,
            link_lost: None,
            started: Instant::now(),
            pipe_deadline: None,
        }
    }

    pub fn outgoing() -> Self {
        Self::new(wire::hex_id(), Queue::Send(VecDeque::new()))
    }
    pub fn incoming(id: String, files: VecDeque<Offer>) -> Self {
        Self::new(id, Queue::Receive(files))
    }

    pub fn id(&self) -> &str {
        self.item.as_ref().map_or(&self.batch_id, |o| &o.id)
    }

    pub fn sender(&self) -> bool {
        matches!(self.queue, Queue::Send(_))
    }

    pub fn grant_expired(&self) -> bool {
        Instant::now() >= self.started + 90 * SECOND
    }

    pub fn flush_prefix(&mut self) {
        if let Some(lost) = self.link_lost.take() {
            let _ = lost.send(());
        }
    }

    pub fn can_cancel(&self, id: &str) -> bool {
        self.id() == id
            || (self.sender() && self.batch_id == id)
            || (matches!(self.batch.state(), Batch::Approved {})
                && matches!(&self.queue, Queue::Receive(files) if files.front().is_some_and(|o| o.id == id)))
    }

    pub fn cancel_remote(&mut self, x: &mut Driver, call: IncomingCall, id: &str) {
        if self.cancel(x) {
            x.reply(call, cancelled(id));
        } else if self.cancel_replies.len() >= 32 {
            x.reply(call, json!({"v":3,"ok":true,"id":id,"state":"verifying"}));
        } else {
            // Publication owns the outcome. Wait for its actual result without
            // preventing the link from serving other control messages.
            self.cancel_replies.push(call);
        }
    }

    pub fn cancel(&mut self, x: &mut Driver) -> bool {
        if !self.commit.try_cancel() {
            if let Queue::Receive(files) = &self.queue {
                self.batch.handle(&B::CancelRemaining {
                    remaining: files.len(),
                });
                if matches!(self.batch.state(), Batch::FinishingCancelledBatch {}) {
                    self.revoke_grant(x);
                }
            }
            return false;
        }
        if matches!(self.batch.state(), Batch::Approved {}) {
            self.revoke_grant(x);
        }
        match self.file.state() {
            FileState::Receiving {} | FileState::Verifying {} => {
                self.file.handle(&F::CancelPending);
                if let Some(stop) = self.stop_read.take() {
                    let _ = stop.send(());
                }
            }
            FileState::Cancelling {} => {}
            _ => self.fail(x, "cancelled"),
        }
        true
    }

    fn revoke_grant(&self, x: &mut Driver) {
        x.history.record(&self.batch_id, cancelled(&self.batch_id));
        if let Queue::Receive(files) = &self.queue
            && let Some(next) = files.front()
        {
            // The corresponding offer can already be queued on the link.
            x.history.record(&next.id, cancelled(&next.id));
        }
    }

    pub fn awaiting_approval(&self) -> bool {
        matches!(self.batch.state(), Batch::AwaitingApproval {})
            || matches!(self.file.state(), FileState::AwaitingApproval {})
    }

    pub fn done(&self) -> bool {
        matches!(
            self.batch.state(),
            Batch::Completed {}
                | Batch::Failed { .. }
                | Batch::Cancelled {}
                | Batch::Interrupted {}
        )
    }

    fn schedule(&mut self, effect: impl Future<Output = Result<Done>> + Send + 'static) {
        debug_assert!(self.pending.is_none());
        self.pending = Some(Box::pin(effect));
    }

    // External input can always preempt this timer. The absolute deadline is
    // never extended by unrelated commands, progress, keepalives or retries.
    fn expire_at(&mut self, at: Instant, reason: &'static str) {
        self.schedule(async move {
            tokio::time::sleep_until(at).await;
            Err(reason)
        });
    }

    pub fn send(&mut self, x: &mut Driver, cmd: Command) {
        self.batch.handle(&B::Send);
        let app = x.app.clone();
        if matches!(self.batch.state(), Batch::Preparing {}) {
            app.retry.lock().unwrap().take();
            self.schedule(async move {
                let (files, resume) = app.prepare(cmd).await?;
                Ok(Done::Prepared(files, resume))
            });
        }
    }

    pub fn manifest(&mut self, x: &mut Driver, call: IncomingCall, summary: Offer) {
        self.batch.handle(&B::Manifest);
        if matches!(self.batch.state(), Batch::AwaitingApproval {}) {
            let Queue::Receive(files) = &self.queue else {
                unreachable!()
            };
            x.app.update(Update::BatchOffer {
                summary,
                names: files.iter().map(|o| o.name.clone()).collect(),
                ids: files.iter().map(|o| o.id.clone()).collect(),
            });
            self.response = Some(call);
            self.expire_at(self.started + 60 * SECOND, "expired");
        }
    }

    pub fn offer(
        &mut self,
        x: &mut Driver,
        call: IncomingCall,
        offer: Offer,
        part: Option<Partial>,
    ) {
        let Queue::Receive(files) = &mut self.queue else {
            unreachable!()
        };
        let matches_next = files.front() == Some(&offer);
        self.pending.take();
        self.response = Some(call);
        self.batch.handle(&B::Offer { matches_next });
        let Batch::Receiving { approved } = *self.batch.state() else {
            // Reject against the incoming id, even if it was never authorized.
            x.reply(
                self.response.take().unwrap(),
                wire::fail(&offer.id, "mismatch"),
            );
            self.batch_action(x);
            return;
        };
        if approved {
            files.pop_front();
        }
        self.started = Instant::now();
        x.app.paused.send_replace([false; 2]);
        self.item = Some(offer.clone());
        self.resuming = part.is_some();
        self.part = part;
        self.commit = Commit::default();
        self.file = file_flow::new();
        self.file.handle(&F::Receive { approved });
        match self.file.state() {
            FileState::AwaitingApproval {} => {
                x.app.update(Update::Offer(offer));
                self.expire_at(self.started + 60 * SECOND, "expired");
            }
            FileState::Staging {} => {
                x.app.update(Update::Receiving(offer));
                self.stage(x);
            }
            _ => unreachable!(),
        }
    }

    pub fn decide(&mut self, x: &mut Driver, accept: bool) {
        if Instant::now() >= self.started + 60 * SECOND {
            return self.fail(x, "expired");
        }
        if !accept {
            return self.fail(x, "rejected");
        }
        self.pending.take();
        if matches!(self.batch.state(), Batch::AwaitingApproval {}) {
            self.batch.handle(&B::Accept);
            self.batch_action(x);
        } else {
            self.file.handle(&F::Accept);
            self.stage(x);
        }
    }

    fn stage(&mut self, x: &Driver) {
        debug_assert!(matches!(self.file.state(), FileState::Staging {}));
        let app = x.app.clone();
        let offer = self.item.clone().unwrap();
        let part = self.part.take();
        let until = self.started + 65 * SECOND;
        self.schedule(
            async move { Ok(Done::Staged(Box::new(app.stage(offer, part, until).await?))) },
        );
    }

    pub fn pipe(&mut self, x: &Driver, pipe: IncomingPipe) {
        self.file.handle(&F::PipeArrived);
        if matches!(self.file.state(), FileState::AcceptingPipe {}) {
            self.pending.take();
            let until = self.pipe_deadline.take().unwrap();
            let reason = x.network_failure();
            self.schedule(async move {
                if Instant::now() >= until {
                    return Err(reason);
                }
                let pipe = tokio::time::timeout_at(until, pipe.accept())
                    .await
                    .map_err(|_| reason)?
                    .map_err(|_| {
                        if reason == "interrupted" {
                            reason
                        } else {
                            "io"
                        }
                    })?;
                Ok(Done::Connected(pipe))
            });
        }
    }

    pub fn complete(&mut self, x: &mut Driver, result: Result<Done>) {
        self.pending.take();
        let event = match result {
            Err(reason) => return self.fail(x, reason),
            Ok(Done::Prepared(files, resume)) => {
                let count = files.len();
                self.queue = Queue::Send(files);
                B::Prepared { count, resume }
            }
            Ok(Done::Granted) => B::Approved,
            Ok(Done::Space) => B::SpaceAvailable,
            Ok(Done::Reconciled(reason)) => B::Reconciled(reason),
            Ok(done) => return self.file_action(x, done),
        };
        self.batch.handle(&event);
        match (event, self.batch.state()) {
            (B::Prepared { .. }, Batch::Sending { .. }) => x.app.update(Update::Waiting),
            (B::Approved, Batch::Sending { .. }) => x.app.update(Update::BatchApproved),
            _ => {}
        }
        self.batch_action(x);
    }

    fn batch_action(&mut self, x: &mut Driver) {
        let app = x.app.clone();
        match *self.batch.state() {
            Batch::CheckingSpace {} => {
                let Queue::Receive(files) = &self.queue else {
                    unreachable!()
                };
                let total = files.iter().map(|o| o.size).sum();
                let until = self.started + 65 * SECOND;
                self.schedule(async move {
                    prepare_until(until, move || {
                        storage::check_space(&app.c, total, app.destination.as_deref())
                    })
                    .await?;
                    Ok(Done::Space)
                });
            }
            Batch::Approved {} => {
                if let Some(call) = self.response.take() {
                    x.history.record(&self.batch_id, Value::Null);
                    x.reply(call, wire::ok(&self.batch_id));
                }
                self.file = file_flow::new();
                self.started = Instant::now();
                self.expire_at(self.started + 90 * SECOND, "expired");
            }
            Batch::Offering {} => {
                let Queue::Send(files) = &self.queue else {
                    unreachable!()
                };
                let Some(size) = files
                    .iter()
                    .try_fold(0u64, |total, (_, o)| total.checked_add(o.size))
                else {
                    return self.fail(x, "too_large");
                };
                app.update(Update::WaitingForBatch {
                    count: files.len(),
                    size,
                });
                let manifest =
                    serde_json::to_string(&files.iter().map(|(_, o)| o).collect::<Vec<_>>());
                let id = self.batch_id.clone();
                self.schedule(async move {
                    let manifest = manifest.map_err(|_| wire::BAD)?;
                    if manifest.len()>batch::MAX_MANIFEST {return Err("too_large");}
                    let mut offset=0;
                    while manifest.len()-offset>12000 {
                        let mut end=offset+12000;
                        while !manifest.is_char_boundary(end) {end-=1;}
                        rpc(&app.peer,json!({"v":3,"op":"batch.part","id":id,"offset":offset,"part":&manifest[offset..end]}),10).await?;
                        offset=end;
                    }
                    let manifest=&manifest[offset..];
                    rpc(
                        &app.peer,
                        json!({"v":3,"op":"batch.offer","id":id,"manifest":manifest}),
                        70,
                    )
                    .await?;
                    Ok(Done::Granted)
                });
            }
            Batch::Sending { resume } => {
                let Queue::Send(files) = &mut self.queue else {
                    unreachable!()
                };
                let (file, offer) = files.pop_front().expect("one authorized item");
                app.paused.send_replace([false; 2]);
                self.item = Some(offer.clone());
                self.handle = match file.open() {
                    Ok(file) => Some(file),
                    Err(e) => return self.fail(x, e),
                };
                self.bytes = 0;
                self.file = file_flow::new();
                self.file.handle(&F::Send { resume });
                if let FileState::Offering { resume } = *self.file.state() {
                    self.schedule(
                        async move { app.offer(&offer, resume).await.map(Done::Accepted) },
                    );
                }
            }
            Batch::Reconciling { reason } => {
                let id = self.id().to_owned();
                let offer = self.item.clone();
                let may_have_saved = self.file.state().may_have_saved();
                self.schedule(async move {
                    let cancel = json!({"v":3,"op":"file.cancel","id":id});
                    let reply = rpc(&app.peer, cancel, 5).await;
                    let reason = match (reply, offer) {
                        (Ok(v), Some(o)) if transfer::saved(&v, &o) => "saved_with_teardown_error",
                        (Ok(v), Some(_)) if v["state"] == "failed" => {
                            wire::error(&v).unwrap_or("io")
                        }
                        (Ok(v), Some(_)) if v["state"] == "cancelled" => reason,
                        // The receiver may have committed while this cancel
                        // was in flight. A lost reply cannot prove cancellation.
                        (_, Some(_)) if may_have_saved => "outcome_unknown",
                        _ => reason,
                    };
                    Ok(Done::Reconciled(reason))
                });
            }
            Batch::Interrupted {} => {
                if let Queue::Send(files) = &mut self.queue
                    && let Some(item) = self.item.take()
                {
                    *app.retry.lock().unwrap() = Some(Retry {
                        peer: app.peer.peer_id(),
                        offers: std::iter::once(item)
                            .chain(files.drain(..).map(|(_, o)| o))
                            .collect(),
                    });
                }
                self.error(x, "interrupted");
            }
            Batch::Cancelled {} => self.error(x, "cancelled"),
            Batch::Failed { reason } => self.error(x, reason),
            Batch::Completed {} => {}
            Batch::Idle {}
            | Batch::Preparing {}
            | Batch::AwaitingApproval {}
            | Batch::FinishingCancelledBatch {}
            | Batch::Receiving { .. } => unreachable!(),
        }
    }

    fn file_action(&mut self, x: &mut Driver, done: Done) {
        let event = match &done {
            Done::Accepted(Some(_)) => F::Accept,
            Done::Accepted(None) => F::AlreadySaved,
            Done::Staged(_) => F::Staged,
            Done::Opened(_) | Done::Connected(_) => F::PipeReady,
            Done::PayloadWritten(_) => F::DataFinished,
            Done::Sent(_) => F::FinSent,
            Done::Received(data) => {
                self.stop_read = None;
                self.link_lost = None;
                if let Err(reason) = received_result(*self.file.state(), data.2) {
                    let Done::Received(data) = done else {
                        unreachable!()
                    };
                    let (part, pipe, _) = *data;
                    self.part = Some(part);
                    self.receipt_pipe = Some(pipe);
                    return self.fail(x, reason);
                }
                F::DataFinished
            }
            Done::Receipt => F::Receipt,
            Done::Published(_) => F::Published,
            _ => unreachable!(),
        };
        self.file.handle(&event);
        let app = x.app.clone();
        let o = self.item.clone().unwrap();
        match (*self.file.state(), done) {
            (FileState::OpeningPipe { resume }, Done::Accepted(Some(v))) => {
                app.update(Update::OpeningPipe { id: o.id.clone() });
                let file = self.handle.take().unwrap();
                self.schedule(async move {
                    Ok(Done::Opened(Box::new(
                        app.open_source(file, &o.id, resume, v).await?,
                    )))
                });
            }
            (FileState::Sending {}, Done::Opened(source)) => {
                app.update(Update::Streaming {
                    id: o.id.clone(),
                    offset: source.offset,
                });
                self.schedule(
                    async move { app.send_data(&o, *source).await.map(Done::PayloadWritten) },
                );
            }
            (FileState::Finishing {}, Done::PayloadWritten(pipe)) => {
                self.schedule(async move { app.finish_data(pipe).await.map(Done::Sent) });
            }
            (FileState::AwaitingReceipt {}, Done::Sent(pipe)) => {
                app.update(Update::AwaitingReceipt { id: o.id.clone() });
                self.schedule(async move { app.receipt(&o, pipe).await.map(|_| Done::Receipt) });
            }
            (FileState::WaitingForPipe {}, Done::Staged(data)) => {
                app.update(Update::OpeningPipe { id: o.id.clone() });
                let (part, file) = *data;
                let mut response = wire::ok(&o.id);
                if self.resuming {
                    response["state"] = "ready".into();
                    response["offset"] = part.bytes.into();
                    response["prefix"] = hex::encode(part.digest.clone().finalize()).into();
                }
                self.part = Some(part);
                self.handle = Some(file);
                let until = Instant::now() + 15 * SECOND;
                self.pipe_deadline = Some(until);
                self.expire_at(until, x.network_failure());
                x.reply(self.response.take().unwrap(), response);
            }
            (FileState::Receiving {}, Done::Connected(mut pipe)) => {
                let mut part = self.part.take().unwrap();
                app.update(Update::Streaming {
                    id: o.id.clone(),
                    offset: part.bytes,
                });
                let file = self.handle.take().unwrap();
                let (stop, cancelled) = tokio::sync::oneshot::channel();
                let (lost, disconnected) = tokio::sync::oneshot::channel();
                self.stop_read = Some(stop);
                self.link_lost = Some(lost);
                self.schedule(async move {
                    let result = tokio::select! {
                        biased;
                        _ = cancelled => Err("cancelled"),
                        result = app.receive_data(&o, &mut pipe, file, &mut part, disconnected) => result,
                    };
                    Ok(Done::Received(Box::new((part, pipe, result))))
                });
            }
            (FileState::Verifying {}, Done::Received(data)) => {
                app.update(Update::Verifying { id: o.id.clone() });
                let (part, pipe, _) = *data;
                self.receipt_pipe = Some(pipe);
                let commit = self.commit.clone();
                self.schedule(
                    async move { app.publish(o, part, commit).await.map(Done::Published) },
                );
            }
            (FileState::Completed {}, Done::Published(saved)) => {
                if let Some(cache) = &app.recovery {
                    cache.remember(&app, &o, None);
                }
                app.update(match saved {
                    SavedDestination::File(path) => Update::Saved(path),
                    SavedDestination::Published(publication) => Update::Published(publication),
                });
                self.record(x, Ok(()));
                self.saved(x);
            }
            (FileState::Completed {}, Done::Receipt | Done::Accepted(None)) => {
                x.history.record(&o.id, Value::Null);
                app.update(Update::Sent(o.name));
                self.saved(x);
            }
            _ => unreachable!("a completion must belong to the current effect"),
        }
    }

    fn saved(&mut self, x: &mut Driver) {
        self.item = None;
        self.commit = Commit::default();
        self.handle = None;
        let remaining = match &self.queue {
            Queue::Send(files) => files.len(),
            Queue::Receive(files) => files.len(),
        };
        self.batch.handle(&B::ItemSaved { remaining });
        self.batch_action(x);
    }

    fn record(&mut self, x: &mut Driver, result: Result<()>) {
        let offer = self.item.as_ref().unwrap();
        let status = terminal(
            offer,
            result.map_err(|e| if e == "interrupted" { "io" } else { e }),
        );
        x.history.record(&offer.id, status.clone());
        for call in self.cancel_replies.drain(..) {
            x.reply(call, status.clone());
        }
        if let Some(pipe) = self.receipt_pipe.take()
            && result != Err("interrupted")
        {
            let app = x.app.clone();
            let cancel_batch = (result.is_ok()
                && matches!(self.batch.state(), Batch::FinishingCancelledBatch {}))
            .then(|| self.batch_id.clone());
            x.jobs.spawn(async move {
                app.send_receipt(pipe, status).await;
                if let Some(id) = cancel_batch {
                    let _ = rpc(&app.peer, json!({"v":3,"op":"file.cancel","id":id}), 5).await;
                }
            });
        }
    }

    fn error(&mut self, x: &mut Driver, reason: &'static str) {
        if let Some(call) = self.response.take() {
            if self.item.is_none() {
                let status = if reason == "cancelled" {
                    cancelled(&self.batch_id)
                } else {
                    Value::Null
                };
                x.history.record(&self.batch_id, status);
            }
            x.reply(call, wire::fail(self.id(), reason));
        }
        x.app.update(Update::TransferError(reason.into()));
    }

    pub fn fail(&mut self, x: &mut Driver, reason: &'static str) {
        if matches!(self.batch.state(), Batch::Reconciling { .. }) {
            return;
        }
        self.pending.take();
        let mut failure = reason;
        if let Some(o) = &self.item {
            self.file.handle(&F::Failed(reason));
            failure = match *self.file.state() {
                FileState::Interrupted {} => {
                    if let Some(cache) = &x.app.recovery
                        && let Some(part) = self.part.take()
                        && part.bytes != 0
                    {
                        cache.remember(&x.app, o, Some(part));
                    }
                    "interrupted"
                }
                FileState::Cancelled { .. } => "cancelled",
                FileState::Failed { reason, .. } => reason,
                _ => unreachable!(),
            };
            // A timed-out commit may yet succeed. The driver closes the link
            // without emitting a false failed or cancelled receipt.
            if !self.sender() && failure != "outcome_unknown" {
                self.record(x, Err(failure));
            }
        }
        self.batch.handle(&B::Failed(failure));
        self.batch_action(x);
    }
}

fn cancelled(id: &str) -> Value {
    json!({"v":3,"ok":true,"id":id,"state":"cancelled"})
}

// A read can complete successfully just before the actor handles cancellation.
fn received_result(state: FileState, result: Result<()>) -> Result<()> {
    if matches!(state, FileState::Cancelling {}) {
        Err("cancelled")
    } else {
        result
    }
}

#[test]
fn cancellation_wins_over_a_queued_successful_read() {
    assert_eq!(
        received_result(FileState::Cancelling {}, Ok(())),
        Err("cancelled")
    );
    assert_eq!(received_result(FileState::Receiving {}, Ok(())), Ok(()));
}
