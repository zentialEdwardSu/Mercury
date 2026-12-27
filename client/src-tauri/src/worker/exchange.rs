use super::{
    Command, Duration, Instant, Intent, Item, Model, Preflight, Reconnect, Result, Session, Shared,
    Update, err, json, outgoing_batch, preparing_batch, preview, start, wait_until,
};
use crate::host::{Code, Metrics};
use mercury_core::Offer;
use statig::{blocking::StateMachine, prelude::*};

const IDLE_SESSION_TIMEOUT: Duration = Duration::from_secs(6);
// A paired sender normally closes after reading the receipt. This bounds a
// silent peer while allowing the core's 5 s receipt write to finish.
const RECEIPT_CLOSE_TIMEOUT: Duration = Duration::from_secs(6);

enum Opening {
    Send { resuming: bool },
    Receive,
    Idle,
}

enum Direction {
    Sending,
    Receiving,
    None,
}

#[derive(Clone, Copy)]
enum OfferPolicy {
    Automatic,
    Manual,
    Reject,
}

fn offer_policy(m: &Model, id: &str) -> OfferPolicy {
    let automatic = !m.temporary && m.preferences.get(id).is_some_and(|p| p.automatic);
    if m.cancel
        || m.stopping
        || m.installing
        || m.peers
            .iter()
            .any(|p| p["id"] == id && p["forgetPending"] == true)
        || m.request.is_some()
        || (cfg!(target_os = "android") && !m.foreground && !automatic && !m.temporary)
    {
        OfferPolicy::Reject
    } else if automatic {
        OfferPolicy::Automatic
    } else {
        OfferPolicy::Manual
    }
}

enum Event {
    Opened(Opening, Instant),
    Cancel(Instant),
    Refresh,
    SendRequested {
        same_peer: bool,
    },
    Respond(bool),
    Offer {
        token: String,
        policy: OfferPolicy,
        now: Instant,
    },
    Prepared,
    OfferingBatch,
    BatchApproved,
    IncomingFile,
    OpeningPipe,
    Streaming,
    Verifying,
    AwaitingReceipt,
    SentNext {
        approved: bool,
    },
    SentLast {
        kindle: bool,
        now: Instant,
    },
    ReceivedNext,
    ReceivedLast {
        kindle: bool,
        now: Instant,
    },
    Rejected(Instant),
    Interrupted {
        resumable: bool,
    },
    OutcomeUnknown {
        incoming: bool,
    },
    RemoteError(String),
    PeerClosed,
    Deadline,
    Failed(String),
}

#[derive(Default)]
enum Action {
    #[default]
    None,
    StartSend,
    StartQueuedSend,
    CancelTransfer,
    Respond {
        token: String,
        accept: bool,
    },
    RejectOffer,
    BeginReceive {
        policy: OfferPolicy,
        new_operation: bool,
    },
    RetainRecovery,
    RecordSent,
    RecordReceived,
    BindFile,
    ShowBatch,
    ShowFile,
    SetOffset,
}

struct Exchange;

impl Exchange {
    fn incoming_offer(event: &Event, context: &mut Action, new_operation: bool) -> Outcome<State> {
        let Event::Offer { token, policy, .. } = event else {
            return Super;
        };
        match policy {
            OfferPolicy::Manual => {
                *context = Action::BeginReceive {
                    policy: *policy,
                    new_operation,
                };
                Transition(State::awaiting_decision(token.clone()))
            }
            OfferPolicy::Automatic => {
                *context = Action::BeginReceive {
                    policy: *policy,
                    new_operation,
                };
                Transition(State::waiting_for_data())
            }
            OfferPolicy::Reject => {
                *context = Action::RejectOffer;
                Handled
            }
        }
    }

    fn sent(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::SentNext { approved } => {
                *context = Action::RecordSent;
                if *approved {
                    Transition(State::negotiating_file())
                } else {
                    Transition(State::waiting_for_approval(false))
                }
            }
            Event::SentLast { kindle, now } => {
                *context = Action::RecordSent;
                if *kindle {
                    Transition(State::idle(*now + IDLE_SESSION_TIMEOUT))
                } else {
                    Transition(State::done(Ok(())))
                }
            }
            _ => Super,
        }
    }

    fn received(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::ReceivedNext => {
                *context = Action::RecordReceived;
                Transition(State::waiting_for_data())
            }
            Event::ReceivedLast { kindle, now } => {
                *context = Action::RecordReceived;
                if *kindle {
                    Transition(State::idle(*now + IDLE_SESSION_TIMEOUT))
                } else {
                    Transition(State::draining(*now + RECEIPT_CLOSE_TIMEOUT))
                }
            }
            _ => Super,
        }
    }

    fn cancel(now: Instant, direction: Direction, context: &mut Action) -> Outcome<State> {
        *context = Action::CancelTransfer;
        Transition(State::Cancelling {
            until: Some(now + Duration::from_secs(7)),
            direction,
        })
    }
}

#[state_machine(initial = "State::opening()", visibility = "pub(self)")]
impl Exchange {
    #[state(superstate = "open")]
    fn opening(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Opened(Opening::Send { resuming }, _) => {
                *context = Action::StartSend;
                Transition(State::preparing(*resuming))
            }
            Event::Opened(Opening::Receive, _) => Transition(State::awaiting_offer()),
            Event::Opened(Opening::Idle, now) => {
                Transition(State::idle(*now + IDLE_SESSION_TIMEOUT))
            }
            _ => Super,
        }
    }

    #[state(superstate = "open", local_storage("until: Instant"))]
    fn idle(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Refresh | Event::Deadline => Transition(State::done(Ok(()))),
            Event::SendRequested { same_peer: true } => {
                *context = Action::StartQueuedSend;
                Transition(State::preparing(false))
            }
            Event::SendRequested { same_peer: false } => Transition(State::done(Ok(()))),
            Event::Offer { .. } => Self::incoming_offer(event, context, true),
            _ => Super,
        }
    }

    #[state(superstate = "open")]
    fn awaiting_offer(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Offer {
                policy: OfferPolicy::Reject,
                now,
                ..
            } => {
                *context = Action::RejectOffer;
                Transition(State::idle(*now + IDLE_SESSION_TIMEOUT))
            }
            Event::Offer { .. } => Self::incoming_offer(event, context, false),
            Event::RemoteError(error) if error == "idle_timeout" => {
                Transition(State::done(Err("sender_timeout".into())))
            }
            _ => Super,
        }
    }

    #[state(superstate = "outgoing")]
    fn preparing(event: &Event, resuming: &bool, context: &mut Action) -> Outcome<State> {
        match event {
            Event::OfferingBatch if !resuming => Self::offer_batch(context),
            Event::Prepared => Transition(State::waiting_for_approval(*resuming)),
            _ => Super,
        }
    }

    fn offer_batch(context: &mut Action) -> Outcome<State> {
        *context = Action::ShowBatch;
        Transition(State::waiting_for_batch_approval())
    }

    #[state(superstate = "outgoing")]
    fn waiting_for_batch_approval(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::BatchApproved => {
                *context = Action::ShowFile;
                Transition(State::negotiating_file())
            }
            _ => Super,
        }
    }

    #[state(superstate = "outgoing")]
    fn negotiating_file(event: &Event, context: &mut Action) -> Outcome<State> {
        // The peer has already approved the batch. Only the per-file
        // protocol exchange remains before the data channel can open.
        match event {
            Event::OpeningPipe => {
                *context = Action::BindFile;
                Transition(State::opening_send_pipe())
            }
            _ => Super,
        }
    }

    #[state(superstate = "outgoing")]
    fn waiting_for_approval(
        event: &Event,
        resuming: &bool,
        context: &mut Action,
    ) -> Outcome<State> {
        match event {
            // Resume grants just one file. Its remaining suffix needs its own approval.
            Event::OfferingBatch if !resuming => Self::offer_batch(context),
            Event::OpeningPipe => {
                *context = Action::BindFile;
                Transition(State::opening_send_pipe())
            }
            _ if *resuming => Self::sent(event, context),
            _ => Super,
        }
    }

    #[state(superstate = "outgoing")]
    fn opening_send_pipe(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Streaming => {
                *context = Action::SetOffset;
                Transition(State::sending())
            }
            _ => Super,
        }
    }

    #[state(superstate = "outgoing")]
    fn sending(event: &Event) -> Outcome<State> {
        match event {
            Event::AwaitingReceipt => Transition(State::awaiting_receipt()),
            _ => Super,
        }
    }

    #[state(superstate = "outgoing")]
    fn awaiting_receipt(event: &Event, context: &mut Action) -> Outcome<State> {
        Self::sent(event, context)
    }

    #[superstate(superstate = "transferring")]
    fn outgoing(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Cancel(now) => Self::cancel(*now, Direction::Sending, context),
            Event::Interrupted { resumable: true } => {
                *context = Action::RetainRecovery;
                Transition(State::recovering())
            }
            _ => Super,
        }
    }

    #[state(superstate = "transferring")]
    #[allow(clippy::ptr_arg)] // Statig infers the owned state field type from this reference.
    fn awaiting_decision(event: &Event, token: &String, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Respond(accept) => {
                *context = Action::Respond {
                    token: token.clone(),
                    accept: *accept,
                };
                if *accept {
                    Transition(State::waiting_for_data())
                } else {
                    Transition(State::declining())
                }
            }
            _ => Super,
        }
    }

    #[state(superstate = "transferring")]
    fn declining() -> Outcome<State> {
        Super
    }

    #[state(superstate = "incoming")]
    fn waiting_for_data(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::IncomingFile => {
                *context = Action::ShowFile;
                Handled
            }
            Event::OpeningPipe => {
                *context = Action::BindFile;
                Transition(State::opening_receive_pipe())
            }
            _ => Super,
        }
    }

    #[state(superstate = "incoming")]
    fn opening_receive_pipe(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Streaming => {
                *context = Action::SetOffset;
                Transition(State::receiving())
            }
            _ => Super,
        }
    }

    #[state(superstate = "incoming")]
    fn receiving(event: &Event) -> Outcome<State> {
        match event {
            Event::Verifying => Transition(State::verifying()),
            _ => Super,
        }
    }

    #[state(superstate = "incoming")]
    fn verifying(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Cancel(_) => {
                *context = Action::CancelTransfer;
                Transition(State::cancelling(None, Direction::Receiving))
            }
            _ => Self::received(event, context),
        }
    }

    #[superstate(superstate = "transferring")]
    fn incoming(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Cancel(now) => Self::cancel(*now, Direction::Receiving, context),
            _ => Super,
        }
    }

    #[state(superstate = "open", local_storage("until: Instant"))]
    fn draining(event: &Event, context: &mut Action) -> Outcome<State> {
        // A non-Kindle sender closes after receiving the last receipt. A new
        // send remains queued for discovery while this connection drains.
        match event {
            Event::Deadline => Transition(State::done(Ok(()))),
            Event::Offer { .. } => Self::incoming_offer(event, context, true),
            Event::Cancel(_)
            | Event::Refresh
            | Event::Interrupted { .. }
            | Event::RemoteError(_)
            | Event::Rejected(_) => Handled,
            _ => Super,
        }
    }

    #[state(superstate = "transferring")]
    fn cancelling(
        event: &Event,
        until: &mut Option<Instant>,
        direction: &Direction,
        context: &mut Action,
    ) -> Outcome<State> {
        match event {
            Event::Cancel(_) => Handled,
            // Core publication and cancellation serialize the commit. Its
            // terminal update determines whether this file was saved.
            Event::Verifying if matches!(direction, Direction::Receiving) => {
                *until = None;
                Handled
            }
            Event::Deadline if until.is_some() => Transition(State::done(Ok(()))),
            Event::Rejected(_) => Transition(State::done(Ok(()))),
            Event::SentNext { .. } if matches!(direction, Direction::Sending) => {
                *context = Action::RecordSent;
                Handled
            }
            Event::SentLast { .. } if matches!(direction, Direction::Sending) => {
                *context = Action::RecordSent;
                Transition(State::done(Ok(())))
            }
            Event::ReceivedNext if matches!(direction, Direction::Receiving) => {
                *context = Action::RecordReceived;
                Handled
            }
            Event::ReceivedLast { .. } if matches!(direction, Direction::Receiving) => {
                Self::received(event, context)
            }
            _ => Super,
        }
    }

    #[superstate(superstate = "open")]
    fn transferring(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Cancel(now) => Self::cancel(*now, Direction::None, context),
            Event::PeerClosed => Transition(State::done(Err("partial_kept".into()))),
            _ => Super,
        }
    }

    #[superstate]
    fn open(event: &Event, context: &mut Action) -> Outcome<State> {
        match event {
            Event::Offer { .. } => {
                *context = Action::RejectOffer;
                Handled
            }
            Event::Rejected(now) => Transition(State::idle(*now + IDLE_SESSION_TIMEOUT)),
            Event::Interrupted { .. } => {
                Transition(State::done(Err(error_message("interrupted").into())))
            }
            Event::RemoteError(error) if error == "saved_with_teardown_error" => {
                Transition(State::needs_review(error_message(error).into()))
            }
            Event::OutcomeUnknown { incoming } => Transition(State::needs_review(
                (if *incoming {
                    "verify_inbox"
                } else {
                    "check_receipt"
                })
                .into(),
            )),
            Event::RemoteError(error) => Transition(State::done(Err(error_message(error).into()))),
            Event::PeerClosed | Event::Cancel(_) => Transition(State::done(Ok(()))),
            Event::Failed(error) => Transition(State::done(Err(error.clone()))),
            _ => Handled,
        }
    }

    #[state]
    fn done(event: &Event, result: &mut Result<()>) -> Outcome<State> {
        if let Event::Failed(error) = event {
            *result = Err(error.clone());
        }
        Handled
    }

    #[state]
    fn recovering() -> Outcome<State> {
        Handled
    }

    #[state(local_storage("message: String"))]
    fn needs_review() -> Outcome<State> {
        Handled
    }
}

fn error_message(error: &str) -> &'static str {
    match error {
        "resume_unavailable" => "no_resume",
        "interrupted" => "await_reconnect",
        "unsupported_file_type" => "unsupported_file",
        "io" => "io",
        "hash" => "hash",
        "length" => "length",
        "no_space" => "no_space",
        "too_large" => "too_large",
        "expired" => "expired",
        "cancelled" => "cancelled",
        "mismatch" => "list_mismatch",
        "saved_with_teardown_error" => "receipt_warning",
        _ => "disconnected",
    }
}

pub(super) async fn run(
    ui: &Shared,
    id: &str,
    peer: &str,
    session: &mut Session,
    intent: Intent,
) -> Result<()> {
    scoped(ui, id, peer, session, intent, None).await
}

pub(super) async fn scoped(
    ui: &Shared,
    id: &str,
    peer: &str,
    session: &mut Session,
    intent: Intent,
    key: Option<&str>,
) -> Result<()> {
    use crate::host::tasks::Scope;
    let mut machine = Exchange.state_machine();
    let mut transfer = ExchangeIo {
        id,
        peer,
        session,
        files: Vec::new(),
        sent: 0,
        total: 0,
        attempts: 0,
        received: 0,
        count: 1,
        wire_id: None,
    };
    let mut changed = {
        let mut m = Scope::lock(ui, key);
        let changed = m.changed.subscribe();
        let (opening, preflight) = match intent {
            Intent::Send(preflight) => (
                Opening::Send {
                    resuming: m.reconnect.is_some(),
                },
                Some(preflight),
            ),
            Intent::Receive => (Opening::Receive, None),
            Intent::Idle => (Opening::Idle, None),
        };
        let event = if m.cancel || m.stopping {
            Event::Cancel(Instant::now())
        } else {
            Event::Opened(opening, Instant::now())
        };
        let action = dispatch(&mut machine, event);
        let result = transfer.apply(&mut m, action, preflight);
        project(&mut machine, &mut m, result);
        m.notify_view();
        changed
    };
    loop {
        let deadline = {
            let mut m = Scope::lock(ui, key);
            let previous_state = std::mem::discriminant(machine.state());
            if let Some(value) = m.pause_change.take() {
                let _ = transfer.session.command(Command::Pause(value));
            }
            if key.is_none() && m.restart && m.request.is_none() && !m.cancel && !m.stopping {
                dispatch(&mut machine, Event::Refresh);
            }
            let event = if m.cancel || m.stopping {
                Some(Event::Cancel(Instant::now()))
            } else if let Some((target, sending)) = &m.request {
                Some(Event::SendRequested {
                    same_peer: *sending && target == id,
                })
            } else {
                m.response
                    .as_ref()
                    .map(|response| Event::Respond(response == "yes"))
            };
            let action = event.map_or(Action::None, |event| dispatch(&mut machine, event));
            if !matches!(action, Action::None)
                || previous_state != std::mem::discriminant(machine.state())
            {
                let result = transfer.apply(&mut m, action, None);
                project(&mut machine, &mut m, result);
                m.notify_view();
            }
            match machine.state() {
                State::Idle { until } | State::Draining { until } => {
                    key.is_none().then_some(*until)
                }
                State::Cancelling { until, .. } => *until,
                State::Done { result } => return result.clone(),
                State::Recovering {} => return Ok(()),
                State::NeedsReview { message } => return Err(message.clone()),
                _ => None,
            }
        };
        let update = tokio::select! {
            biased;
            _ = changed.changed() => continue,
            update = transfer.session.next() => update,
            _ = wait_until(deadline) => {
                let mut m = Scope::lock(ui,key);
                dispatch(&mut machine, Event::Deadline);
                project(&mut machine, &mut m, Ok(()));
                m.notify_view();
                continue;
            }
        };
        let mut m = Scope::lock(ui, key);
        let was_busy = m.busy;
        let result = transfer.update(&mut m, &mut machine, update);
        project(&mut machine, &mut m, result);
        if was_busy && !m.busy {
            m.wake();
        }
        m.notify_view();
    }
}

fn dispatch(machine: &mut StateMachine<Exchange>, event: Event) -> Action {
    let mut action = Action::None;
    machine.handle_with_context(&event, &mut action);
    action
}

fn project(machine: &mut StateMachine<Exchange>, m: &mut Model, result: Result<()>) {
    if let Err(error) = result {
        dispatch(machine, Event::Failed(error));
    }
    let state = machine.state();
    m.busy = m.request.is_some()
        || match state {
            State::Idle { .. } | State::Draining { .. } => false,
            State::Done { result: Err(_) } => true,
            State::Done { .. } => {
                m.active.is_some() || m.reconnect.is_some() || (m.cancel && m.busy)
            }
            _ => true,
        };
    if !matches!(state, State::Sending {} | State::Receiving {}) {
        m.paused = false;
        m.pause_change = None;
    }
    let phase = match state {
        State::Preparing { .. } => Some("preparing"),
        State::WaitingForBatchApproval {}
        | State::WaitingForApproval { .. }
        | State::WaitingForData {}
        | State::Declining {} => Some("waiting"),
        State::AwaitingDecision { .. } => Some("asking"),
        State::NegotiatingFile {} => Some("negotiatingFile"),
        State::OpeningSendPipe {} | State::OpeningReceivePipe {} => Some("openingPipe"),
        State::Sending {} => Some("sending"),
        State::Receiving {} => Some("receiving"),
        State::Verifying {} => Some("verifying"),
        State::AwaitingReceipt {} => Some("awaitingReceipt"),
        State::Cancelling { .. } => Some("cancelling"),
        State::Recovering {} => Some("reconnecting"),
        _ => None,
    };
    if let Some(active) = &mut m.active
        && let Some(phase) = phase
    {
        active["phase"] = phase.into();
        if matches!(state, State::AwaitingReceipt {} | State::Verifying {}) {
            active["bytes"] = active["size"].clone();
        }
        let metrics = active.clone();
        m.journal.phase(phase, &metrics);
    }
    match state {
        State::Idle { .. } | State::Draining { .. } => m.stage = "discovering",
        State::Preparing { .. } => m.stage = "preparing",
        State::AwaitingOffer {} => m.stage = "awaiting_files",
        State::WaitingForData {} => m.stage = "awaiting_transfer",
        State::Cancelling { .. } => m.stage = "cancelling",
        State::Recovering {} => m.stage = "reconnecting",
        State::NeedsReview { message } => m.error = Some(message.clone()),
        State::Done { result: Err(error) } if !m.cancel && !m.stopping => {
            m.error = Some(error.clone());
        }
        _ => {}
    }
    if matches!(state, State::Done { .. } | State::NeedsReview { .. }) {
        m.close_operation();
    }
}

struct ExchangeIo<'a> {
    id: &'a str,
    peer: &'a str,
    session: &'a mut Session,
    files: Vec<Item>,
    sent: usize,
    total: usize,
    attempts: u8,
    received: usize,
    count: usize,
    wire_id: Option<String>,
}

impl ExchangeIo<'_> {
    fn apply(&mut self, m: &mut Model, action: Action, preflight: Option<Preflight>) -> Result<()> {
        match action {
            Action::StartSend | Action::StartQueuedSend => {
                if matches!(action, Action::StartQueuedSend) {
                    m.request.take();
                }
                self.attempts = m.reconnect.as_ref().map_or(0, |retry| retry.attempts);
                self.sent = 0;
                self.wire_id = None;
                (self.files, self.total) = start(m, self.session, self.peer, preflight)?;
            }
            Action::CancelTransfer => {
                // The command queue can close before its last update is read.
                // Keep listening so an authoritative receipt can still win.
                let _ = self.session.command(Command::Cancel);
                m.response = None;
                m.prompt = None;
            }
            Action::Respond { token, accept } => {
                m.response = None;
                self.session
                    .command(if accept {
                        Command::Accept(token)
                    } else {
                        Command::Reject(token)
                    })
                    .map_err(err)?;
            }
            Action::None => {}
            Action::RejectOffer | Action::BeginReceive { .. } => {
                unreachable!("offer action without offer")
            }
            Action::RetainRecovery => unreachable!("recovery action without interruption"),
            Action::RecordSent
            | Action::RecordReceived
            | Action::BindFile
            | Action::ShowBatch
            | Action::ShowFile
            | Action::SetOffset => {
                unreachable!("core update action without its event")
            }
        }
        Ok(())
    }

    fn update(
        &mut self,
        m: &mut Model,
        machine: &mut StateMachine<Exchange>,
        update: Option<Update>,
    ) -> Result<()> {
        let peer = self.peer;
        match update {
            Some(Update::Offer(offer)) => {
                let message = offer.name.clone();
                let ids = vec![offer.id.clone()];
                self.offer(m, machine, offer, message, ids)?;
            }
            Some(Update::BatchOffer {
                mut summary,
                names,
                ids,
            }) => {
                if names.len() > 1 {
                    summary.name = names[0].clone();
                }
                self.offer(m, machine, summary, preview(&names), ids)?;
            }
            Some(Update::Waiting) => {
                dispatch(machine, Event::Prepared);
            }
            Some(Update::WaitingForBatch { count, size }) => {
                if matches!(dispatch(machine, Event::OfferingBatch), Action::ShowBatch) {
                    let mut batch = outgoing_batch(peer, count, size);
                    if let Some(file) = self.files.get(self.sent) {
                        batch["name"] = file.display_name().into();
                    }
                    m.active = Some(batch);
                }
            }
            Some(Update::BatchApproved) => {
                if matches!(dispatch(machine, Event::BatchApproved), Action::ShowFile) {
                    self.show_outgoing_file(m);
                }
            }
            Some(Update::Receiving(offer)) => {
                if matches!(dispatch(machine, Event::IncomingFile), Action::ShowFile) {
                    m.wire_id = Some(offer.id.clone());
                    self.wire_id = Some(offer.id);
                    m.active = Some(json!({"name":offer.name,"bytes":0,"size":offer.size,
                        "peer":peer,"index":self.received+1,"count":self.count,"incoming":true,"phase":"waiting"}));
                }
            }
            Some(Update::OpeningPipe { id }) => {
                if self.wire_id.as_ref().is_none_or(|current| current == &id)
                    && matches!(dispatch(machine, Event::OpeningPipe), Action::BindFile)
                {
                    self.wire_id = Some(id);
                }
            }
            Some(Update::Streaming { id, offset }) if self.wire_id.as_ref() == Some(&id) => {
                if matches!(dispatch(machine, Event::Streaming), Action::SetOffset)
                    && let Some(active) = &mut m.active
                {
                    active["bytes"] = offset.into();
                    if offset > 0 {
                        let metrics = Metrics::active(active);
                        m.journal.record(Code::Resume, metrics);
                    }
                    #[cfg(all(test, windows))]
                    eprintln!("stream offset={offset}");
                }
            }
            Some(Update::Progress { id, bytes, size }) => {
                if self.wire_id.as_ref() == Some(&id)
                    && let Some(active) = &mut m.active
                    && active["bytes"].as_u64().unwrap_or(0) <= bytes
                {
                    active["bytes"] = bytes.into();
                    active["size"] = size.into();
                }
            }
            Some(Update::Verifying { id }) if self.wire_id.as_ref() == Some(&id) => {
                dispatch(machine, Event::Verifying);
            }
            Some(Update::AwaitingReceipt { id }) if self.wire_id.as_ref() == Some(&id) => {
                dispatch(machine, Event::AwaitingReceipt);
            }
            Some(
                Update::Streaming { .. }
                | Update::Verifying { .. }
                | Update::AwaitingReceipt { .. },
            ) => {}
            Some(Update::Sent(_)) => {
                let last = self.sent + 1 == self.files.len();
                let event = if last {
                    Event::SentLast {
                        kindle: self.session.remote() == "kindle",
                        now: Instant::now(),
                    }
                } else {
                    // A resumed item was authorized alone, unlike the
                    // remaining items of an already approved manifest.
                    Event::SentNext {
                        approved: self.attempts == 0,
                    }
                };
                if !matches!(dispatch(machine, event), Action::RecordSent) {
                    return Ok(());
                }
                let resumed = self.attempts > 0;
                self.attempts = 0;
                self.wire_id = None;
                let item = self.files.get(self.sent).ok_or("list_expired")?;
                m.sent(item, peer);
                self.sent += 1;
                if last {
                    m.active = None;
                    m.complete_transfer(&item.name, peer, false, self.total);
                } else if resumed && self.files.len() - self.sent > 1 {
                    // The resumed receipt does not grant the remaining manifest.
                    m.active = Some(preparing_batch(peer, &self.files[self.sent..])?);
                } else {
                    self.show_outgoing_file(m);
                }
            }
            Some(Update::Published(publication)) => {
                if self.accept_receipt(machine) {
                    let name = publication.name.clone();
                    m.published(publication, peer);
                    self.receipt(m, &name);
                }
            }
            #[cfg(target_os = "android")]
            Some(Update::Saved(_)) => return Err("no_destination".into()),
            #[cfg(windows)]
            Some(Update::Saved(path)) => {
                if self.accept_receipt(machine) {
                    m.saved(&path, peer, self.received == 0);
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or_default();
                    self.receipt(m, name);
                }
            }
            Some(Update::TransferError(error) | Update::Error(error)) => {
                m.journal.failure(
                    Code::TransferError,
                    crate::host::diagnostics::Failure::text("mercury_core::Update", &error),
                );
                self.transfer_error(m, machine, error);
            }
            Some(Update::Closed) | None => {
                dispatch(machine, Event::PeerClosed);
            }
        }
        Ok(())
    }

    fn show_outgoing_file(&self, m: &mut Model) {
        m.active = self.files.get(self.sent).map(|file| {
            json!({
                "name":file.display_name(),"size":file.size,"bytes":0,"peer":self.peer,
                "incoming":false,"index":self.total-self.files.len()+self.sent+1,
                "count":self.total,"phase":"waiting"
            })
        });
    }

    fn offer(
        &mut self,
        m: &mut Model,
        machine: &mut StateMachine<Exchange>,
        offer: Offer,
        message: String,
        ids: Vec<String>,
    ) -> Result<()> {
        let count = ids.len();
        let policy = offer_policy(m, self.id);
        let action = dispatch(
            machine,
            Event::Offer {
                token: offer.id.clone(),
                policy,
                now: Instant::now(),
            },
        );
        match action {
            Action::RejectOffer => {
                self.session
                    .command(Command::Reject(offer.id))
                    .map_err(err)?;
                m.journal.note(Code::Declined);
            }
            Action::BeginReceive {
                policy,
                new_operation,
            } => {
                let peer = self.peer;
                self.received = 0;
                self.count = count;
                self.wire_id = None;
                // Match the original random wire IDs, never a peer name, path
                // or receipt timestamp. A resumed file and its separately
                // approved suffix still belong to the same gallery card.
                let prior = m.queue.iter().position(|j| {
                    j.target == self.id
                        && j.request.is_none()
                        && !j.expired()
                        && !m.temporary
                        && j.manifest
                            .get(j.receipts.len()..)
                            .is_some_and(|remaining| remaining.starts_with(&ids))
                });
                if let Some(i) = prior {
                    let mut op = m.queue.remove(i).unwrap();
                    op.problem = None;
                    op.expires = None;
                    op.closing = false;
                    op.stage = "awaiting_files";
                    m.current = op;
                } else {
                    if new_operation {
                        m.begin_operation();
                    }
                    m.manifest = ids;
                    m.total = count;
                    m.size = offer.size;
                }
                m.wire_id = Some(offer.id.clone());
                m.active = Some(
                    json!({"name":offer.name,"bytes":0,"size":offer.size,"peer":peer,
                    "index":(count == 1).then_some(1),"count":count,"incoming":true,"phase":"waiting"}),
                );
                match policy {
                    OfferPolicy::Automatic => {
                        self.session
                            .command(Command::Accept(offer.id))
                            .map_err(err)?;
                        m.journal.note(Code::Automatic);
                    }
                    OfferPolicy::Manual => m
                        .ask(json!({"kind":"receive","peer":peer,"message":message,
                        "size":offer.size,"count":count})),
                    OfferPolicy::Reject => unreachable!("rejected offer cannot begin receiving"),
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn accept_receipt(&self, machine: &mut StateMachine<Exchange>) -> bool {
        let event = if self.received + 1 == self.count {
            Event::ReceivedLast {
                kindle: self.session.remote() == "kindle",
                now: Instant::now(),
            }
        } else {
            Event::ReceivedNext
        };
        matches!(dispatch(machine, event), Action::RecordReceived)
    }

    fn receipt(&mut self, m: &mut Model, name: &str) {
        self.received += 1;
        self.wire_id = None;
        if let Some(active) = &mut m.active {
            active["bytes"] = 0.into();
        }
        if self.received == self.count {
            if m.receipts.len() < m.total && m.manifest.len() == m.total {
                let idle = crate::host::Operation {
                    target: self.id.into(),
                    ..crate::host::Operation::idle()
                };
                let mut op = std::mem::replace(&mut m.current, idle);
                op.expires = Some(Instant::now() + Duration::from_secs(300));
                op.wire_id = op.manifest.get(op.receipts.len()).cloned();
                op.stage = "queued";
                op.busy = true;
                m.queue.push_back(op);
                m.wake();
            } else {
                m.active = None;
                m.complete_transfer(name, self.peer, true, m.total.max(self.count));
            }
        }
    }

    fn transfer_error(
        &mut self,
        m: &mut Model,
        machine: &mut StateMachine<Exchange>,
        error: String,
    ) {
        let peer = self.peer;
        if self.session.silence_expired() {
            m.journal.note(Code::Silent);
        }
        let cause = match error.as_str() {
            "interrupted" => Some(Code::Interrupted),
            "expired" | "idle_timeout" => Some(Code::Expired),
            "mismatch" | "hash" | "length" => Some(Code::Mismatch),
            "no_space" => Some(Code::Space),
            "resume_unavailable" => Some(Code::ResumeUnavailable),
            _ => None,
        };
        if let Some(code) = cause {
            m.journal.record(
                code,
                m.active.as_ref().map(Metrics::active).unwrap_or_default(),
            );
        }
        let retry =
            if error == "interrupted" && !m.cancel && !m.stopping && self.sent < self.files.len() {
                self.session.take_retry()
            } else {
                None
            };
        let interrupted = error == "interrupted";
        if interrupted
            && matches!(
                dispatch(
                    machine,
                    Event::Interrupted {
                        resumable: retry.is_some()
                    }
                ),
                Action::RetainRecovery
            )
        {
            m.expires = Some(Instant::now() + Duration::from_secs(300));
            m.reconnect = Some(Reconnect {
                id: self.id.into(),
                retry: retry.expect("verified recovery token"),
                files: self.files.split_off(self.sent),
                attempts: self.attempts,
                manual: false,
                total: self.total,
            });
            return;
        }
        let mut incoming = false;
        if interrupted && !m.temporary && m.active.as_ref().is_some_and(|a| a["incoming"] == true) {
            m.problem = Some("await_reconnect".into());
            m.expires = Some(Instant::now() + Duration::from_secs(300));
            return;
        }
        if !matches!(
            error.as_str(),
            "cancelled" | "rejected" | "expired" | "idle_timeout"
        ) && let Some(a) = m.active.clone()
        {
            m.retain_failure(&a, error_message(&error));
        }
        if let Some(active) = m.active.take() {
            incoming = active["incoming"] == true;
            let label = if m.total > 1 && m.receipts.is_empty() && error == "rejected" {
                format!("/batch/{}", m.total)
            } else {
                active["name"].as_str().unwrap_or_default().to_string()
            };
            m.history(
                &label,
                active["size"].as_u64().unwrap_or(0),
                peer,
                incoming,
                match error.as_str() {
                    "rejected" => "rejected",
                    "cancelled" => "cancelled",
                    "outcome_unknown" => "outcome_unknown",
                    "saved_with_teardown_error" => "receipt_error",
                    _ => "incomplete",
                },
            );
        }
        // The interruption event already settled the exchange above.
        if interrupted {
            return;
        }
        let event = match error.as_str() {
            "rejected" => {
                if self.sent < self.files.len() {
                    m.error = Some("peer_declined".into());
                }
                m.prompt = None;
                if !m.receipts.is_empty() {
                    let total = m.total;
                    m.complete_transfer("", peer, incoming, total);
                }
                self.files.clear();
                Event::Rejected(Instant::now())
            }
            "outcome_unknown" => Event::OutcomeUnknown { incoming },
            _ => Event::RemoteError(error),
        };
        dispatch(machine, event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_blocks_automatic_receives_until_the_result_returns() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = Model::load_named(dir.path(), "device".into()).unwrap();
        model
            .preferences
            .entry("peer".into())
            .or_default()
            .automatic = true;
        assert!(matches!(
            offer_policy(&model, "peer"),
            OfferPolicy::Automatic
        ));
        model.request = Some(("peer".into(), true));
        assert!(!model.set_installer_active(true));
        model.request = None;
        assert!(model.set_installer_active(true));
        assert!(!model.set_installer_active(true));
        model.set_foreground(false);
        assert!(matches!(offer_policy(&model, "peer"), OfferPolicy::Reject));
        assert!(model.set_installer_active(false));
        assert!(!model.set_installer_active(true));
        assert!(matches!(
            offer_policy(&model, "peer"),
            OfferPolicy::Automatic
        ));
    }

    #[test]
    fn final_receipt_keeps_session_open_without_consuming_the_next_send() {
        let now = Instant::now();
        let mut machine = Exchange.state_machine();
        dispatch(&mut machine, Event::Opened(Opening::Receive, now));
        assert!(matches!(machine.state(), State::AwaitingOffer {}));
        dispatch(
            &mut machine,
            Event::Offer {
                token: "batch".into(),
                policy: OfferPolicy::Automatic,
                now,
            },
        );
        dispatch(&mut machine, Event::OpeningPipe);
        dispatch(&mut machine, Event::Streaming);
        dispatch(&mut machine, Event::Verifying);
        dispatch(&mut machine, Event::ReceivedLast { kindle: false, now });

        dispatch(&mut machine, Event::Refresh);
        assert!(matches!(
            dispatch(&mut machine, Event::SendRequested { same_peer: true }),
            Action::None
        ));
        assert!(
            matches!(machine.state(), State::Draining { until } if *until > now + Duration::from_secs(5))
        );
        dispatch(&mut machine, Event::PeerClosed);
        assert!(matches!(machine.state(), State::Done { result: Ok(()) }));
    }

    #[test]
    fn cancellation_cannot_create_a_reconnect() {
        let now = Instant::now();
        let mut machine = Exchange.state_machine();
        dispatch(
            &mut machine,
            Event::Opened(Opening::Send { resuming: false }, now),
        );
        assert!(matches!(
            dispatch(&mut machine, Event::Cancel(now)),
            Action::CancelTransfer
        ));
        assert!(matches!(
            dispatch(&mut machine, Event::Cancel(now)),
            Action::None
        ));
        assert!(matches!(
            dispatch(&mut machine, Event::Interrupted { resumable: true }),
            Action::None
        ));
        assert!(matches!(machine.state(), State::Done { result: Err(_) }));
    }

    #[test]
    fn outgoing_phases_follow_core_events_and_ignore_late_or_out_of_order_updates() {
        let temp = tempfile::tempdir().unwrap();
        let mut model = Model::load_named(temp.path(), "test".into()).unwrap();
        let now = Instant::now();
        let mut machine = Exchange.state_machine();
        model.active = Some(json!({"bytes":0,"size":0}));
        let opened = Event::Opened(Opening::Send { resuming: false }, now);
        for (event, phase) in [
            (opened, "preparing"),
            (Event::OpeningPipe, "preparing"),
            (Event::Prepared, "waiting"),
            (Event::SentNext { approved: false }, "waiting"),
            (Event::Streaming, "waiting"),
            (Event::OpeningPipe, "openingPipe"),
            (Event::Streaming, "sending"),
            (Event::AwaitingReceipt, "awaitingReceipt"),
            (Event::Streaming, "awaitingReceipt"),
        ] {
            let action = dispatch(&mut machine, event);
            assert!(!matches!(action, Action::RecordSent));
            project(&mut machine, &mut model, Ok(()));
            assert_eq!(model.active.as_ref().unwrap()["phase"], phase);
            assert!(model.completions.is_empty());
        }
        assert!(matches!(
            dispatch(&mut machine, Event::SentNext { approved: false }),
            Action::RecordSent
        ));
        assert!(matches!(machine.state(), State::WaitingForApproval { .. }));
    }

    #[test]
    fn approved_files_do_not_request_approval_again_but_resumed_suffix_does() {
        let now = Instant::now();
        for resumed in [false, true] {
            let mut machine = Exchange.state_machine();
            dispatch(
                &mut machine,
                Event::Opened(Opening::Send { resuming: resumed }, now),
            );
            if resumed {
                dispatch(&mut machine, Event::Prepared);
            } else {
                dispatch(&mut machine, Event::OfferingBatch);
                dispatch(&mut machine, Event::BatchApproved);
                assert!(matches!(machine.state(), State::NegotiatingFile {}));
            }
            assert!(matches!(
                dispatch(&mut machine, Event::OpeningPipe),
                Action::BindFile
            ));
            dispatch(&mut machine, Event::Streaming);
            dispatch(&mut machine, Event::AwaitingReceipt);
            dispatch(&mut machine, Event::SentNext { approved: !resumed });
            if resumed {
                assert!(matches!(machine.state(), State::WaitingForApproval { .. }));
                dispatch(&mut machine, Event::OfferingBatch);
                assert!(matches!(machine.state(), State::WaitingForBatchApproval {}));
            } else {
                assert!(matches!(machine.state(), State::NegotiatingFile {}));
            }
        }
    }

    #[test]
    fn premature_publication_is_ignored_and_committed_receive_wins_cancellation() {
        let now = Instant::now();
        let mut machine = Exchange.state_machine();
        dispatch(&mut machine, Event::Opened(Opening::Receive, now));
        dispatch(
            &mut machine,
            Event::Offer {
                token: "file".into(),
                policy: OfferPolicy::Manual,
                now,
            },
        );
        let published = || Event::ReceivedLast { kindle: false, now };
        assert!(matches!(dispatch(&mut machine, published()), Action::None));
        dispatch(&mut machine, Event::Respond(true));
        dispatch(&mut machine, Event::OpeningPipe);
        dispatch(&mut machine, Event::Streaming);
        assert!(matches!(dispatch(&mut machine, published()), Action::None));
        dispatch(&mut machine, Event::Verifying);
        dispatch(&mut machine, Event::Streaming);
        assert!(matches!(machine.state(), State::Verifying {}));
        dispatch(&mut machine, Event::Cancel(now));
        dispatch(&mut machine, Event::Deadline);
        assert!(matches!(
            machine.state(),
            State::Cancelling { until: None, .. }
        ));
        assert!(matches!(
            dispatch(&mut machine, published()),
            Action::RecordReceived
        ));
        assert!(matches!(machine.state(), State::Draining { .. }));
    }

    #[test]
    fn verifying_update_invalidates_the_cancel_deadline_during_receive() {
        let now = Instant::now();
        let mut machine = Exchange.state_machine();
        dispatch(&mut machine, Event::Opened(Opening::Receive, now));
        dispatch(
            &mut machine,
            Event::Offer {
                token: "file".into(),
                policy: OfferPolicy::Automatic,
                now,
            },
        );
        dispatch(&mut machine, Event::OpeningPipe);
        dispatch(&mut machine, Event::Streaming);
        assert!(matches!(
            dispatch(&mut machine, Event::Cancel(now)),
            Action::CancelTransfer
        ));
        assert!(matches!(
            machine.state(),
            State::Cancelling { until: Some(_), .. }
        ));
        dispatch(&mut machine, Event::Verifying);
        dispatch(&mut machine, Event::Deadline);
        assert!(matches!(
            machine.state(),
            State::Cancelling { until: None, .. }
        ));
        dispatch(&mut machine, Event::RemoteError("cancelled".into()));
        assert!(matches!(machine.state(), State::Done { .. }));
    }

    #[test]
    fn cancellation_preserves_the_direction_specific_warning_when_saving_is_uncertain() {
        let now = Instant::now();
        for (incoming, message) in [(true, "verify_inbox"), (false, "check_receipt")] {
            let temp = tempfile::tempdir().unwrap();
            let mut model = Model::load_named(temp.path(), "test".into()).unwrap();
            let mut machine = Exchange.state_machine();
            if incoming {
                dispatch(&mut machine, Event::Opened(Opening::Receive, now));
                dispatch(
                    &mut machine,
                    Event::Offer {
                        token: "file".into(),
                        policy: OfferPolicy::Automatic,
                        now,
                    },
                );
            } else {
                dispatch(
                    &mut machine,
                    Event::Opened(Opening::Send { resuming: false }, now),
                );
            }
            dispatch(&mut machine, Event::Cancel(now));
            model.cancel = true;
            dispatch(&mut machine, Event::OutcomeUnknown { incoming });
            project(&mut machine, &mut model, Ok(()));
            assert_eq!(model.error.as_deref(), Some(message));
            assert!(model.completions.is_empty());
            assert!(matches!(machine.state(), State::NeedsReview { .. }));
            assert_eq!(model.stage, "closing");
            assert!(model.snapshot()["tasks"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn closing_retires_the_prompt_and_keeps_a_late_save_warning_visible() {
        let temp = tempfile::tempdir().unwrap();
        let mut model = Model::load_named(temp.path(), "test".into()).unwrap();
        model.begin_operation();
        model.ask(json!({"kind":"confirm"}));
        model.active = Some(json!({"phase":"awaitingReceipt"}));
        let mut machine = Exchange.state_machine();
        let now = Instant::now();
        dispatch(
            &mut machine,
            Event::Opened(Opening::Send { resuming: false }, now),
        );
        dispatch(&mut machine, Event::Cancel(now));
        model.cancel = true;
        dispatch(
            &mut machine,
            Event::RemoteError("saved_with_teardown_error".into()),
        );
        project(&mut machine, &mut model, Ok(()));
        let view = model.snapshot();
        assert_eq!(view["error"], "receipt_warning");
        assert!(view["prompt"].is_null());
        assert_eq!(model.stage, "closing");
        assert!(view["tasks"].as_array().unwrap().is_empty());
    }

    #[test]
    fn cached_resume_receipt_can_complete_without_opening_a_pipe() {
        let now = Instant::now();
        let mut machine = Exchange.state_machine();
        dispatch(
            &mut machine,
            Event::Opened(Opening::Send { resuming: true }, now),
        );
        dispatch(&mut machine, Event::Prepared);
        assert!(matches!(
            dispatch(&mut machine, Event::SentLast { kindle: false, now }),
            Action::RecordSent
        ));
        assert!(matches!(machine.state(), State::Done { result: Ok(()) }));
    }
}
