//! The authenticated Kindle client owns one file slot and its power lease.
use super::TRANSFER_BUDGET;
use mercury_core::{Command, Session};
use peer_platform_kindle::{KindlePowerManager, KindleTransferGuard};
use statig::prelude::*;
use std::{
    io,
    time::{Duration, Instant},
};

pub(super) struct Lease {
    guard: TransferGuard,
    started: Instant,
    last_progress: Option<Instant>,
    sending: bool,
    batch_remaining: usize,
}

enum TransferGuard {
    Real {
        _guard: KindleTransferGuard,
    },
    #[cfg(test)]
    Simulated,
}

pub(super) enum IncomingOffer {
    Opened,
    DeferredSend,
    Ignored,
}

impl Lease {
    fn acquire(power: &KindlePowerManager, sending: bool) -> io::Result<Self> {
        Ok(Self {
            guard: TransferGuard::Real {
                _guard: power.acquire_transfer(TRANSFER_BUDGET)?,
            },
            started: Instant::now(),
            last_progress: None,
            sending,
            batch_remaining: 0,
        })
    }
}

enum Action<'a> {
    Send(Option<Command>, &'a Session, &'a KindlePowerManager),
    Offer(Option<String>, usize, &'a mut Option<Lease>),
    Reply(String, bool, &'a Session, &'a KindlePowerManager),
    Receive,
    Waiting,
    WaitingForBatch,
    BatchApproved,
    OpenPipe(Option<String>),
    Stream(String),
    Verify(String),
    AwaitReceipt(String),
    Finished(Option<Lease>),
    Saved,
    NextFile,
    Progress(bool),
    Renew(&'a KindlePowerManager),
}

struct Context<'a> {
    action: Action<'a>,
    result: io::Result<bool>,
}

struct Transfer;

#[state_machine(initial = "State::idle()")]
impl Transfer {
    #[state(superstate = "available")]
    fn idle(context: &mut Context<'_>) -> Outcome<State> {
        match &mut context.action {
            Action::Offer(id, count, _) => {
                context.result = Ok(true);
                Transition(State::offered(id.take().expect("transfer id"), *count))
            }
            Action::Send(command, session, power) => {
                match Lease::acquire(power, true).and_then(|lease| {
                    session.command(command.take().expect("file command"))?;
                    Ok(lease)
                }) {
                    Ok(lease) => {
                        context.result = Ok(true);
                        Transition(State::sending(Some(lease)))
                    }
                    Err(error) => {
                        context.result = Err(error);
                        Handled
                    }
                }
            }
            _ => Super,
        }
    }

    #[state(superstate = "available")]
    fn offered(id: &String, batch_count: &usize, context: &mut Context<'_>) -> Outcome<State> {
        match &mut context.action {
            Action::Reply(offered, accept, session, power) if id == offered => {
                if *accept {
                    match Lease::acquire(power, false).and_then(|lease| {
                        session.command(Command::Accept(id.clone()))?;
                        Ok(lease)
                    }) {
                        Ok(mut lease) => {
                            lease.batch_remaining = *batch_count;
                            context.result = Ok(true);
                            if *batch_count == 0 {
                                Transition(State::receiving(Some(lease)))
                            } else {
                                Transition(State::awaiting_batch_file(Some(lease)))
                            }
                        }
                        Err(error) => {
                            context.result = Err(error);
                            Handled
                        }
                    }
                } else {
                    context.result = session.command(Command::Reject(id.clone())).map(|()| true);
                    if context.result.is_ok() {
                        Transition(State::rejecting())
                    } else {
                        Handled
                    }
                }
            }
            _ => Super,
        }
    }

    #[state(superstate = "available")]
    fn rejecting() -> Outcome<State> {
        Super
    }

    #[state(superstate = "starting")]
    fn sending(lease: &mut Option<Lease>, context: &mut Context<'_>) -> Outcome<State> {
        match &mut context.action {
            Action::Waiting => {
                context.result = Ok(true);
                Transition(State::waiting_for_approval(lease.take()))
            }
            Action::WaitingForBatch => {
                context.result = Ok(true);
                Transition(State::waiting_for_batch_approval(lease.take()))
            }
            Action::Offer(id, count, deferred) => {
                context.result = Ok(true);
                **deferred = lease.take();
                Transition(State::offered(id.take().expect("transfer id"), *count))
            }
            _ => Super,
        }
    }

    #[state(superstate = "starting", local_storage("lease: Option<Lease>"))]
    fn waiting_for_approval() -> Outcome<State> {
        Super
    }

    #[state(superstate = "active")]
    fn waiting_for_batch_approval(
        lease: &mut Option<Lease>,
        context: &mut Context<'_>,
    ) -> Outcome<State> {
        match context.action {
            Action::BatchApproved => {
                context.result = Ok(true);
                Transition(State::waiting_for_approval(lease.take()))
            }
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn awaiting_batch_file(lease: &mut Option<Lease>, context: &mut Context<'_>) -> Outcome<State> {
        match context.action {
            Action::Receive => {
                context.result = Ok(true);
                Transition(State::receiving(lease.take()))
            }
            _ => Super,
        }
    }

    #[state(superstate = "starting", local_storage("lease: Option<Lease>"))]
    fn receiving() -> Outcome<State> {
        Super
    }

    #[superstate(superstate = "active")]
    fn starting(lease: &mut Option<Lease>, context: &mut Context<'_>) -> Outcome<State> {
        match &mut context.action {
            Action::OpenPipe(id) => {
                context.result = Ok(true);
                Transition(State::opening_pipe(
                    lease.take(),
                    id.take().expect("opening transfer id"),
                ))
            }
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn opening_pipe(
        lease: &mut Option<Lease>,
        id: &mut String,
        context: &mut Context<'_>,
    ) -> Outcome<State> {
        match &context.action {
            Action::Stream(started) if id == started => {
                context.result = Ok(true);
                Transition(State::streaming(lease.take(), std::mem::take(id)))
            }
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn streaming(
        lease: &mut Option<Lease>,
        id: &mut String,
        context: &mut Context<'_>,
    ) -> Outcome<State> {
        let active = lease.as_mut().expect("active file power lease");
        match &context.action {
            Action::Verify(verified) if id == verified && !active.sending => {
                context.result = Ok(true);
                Transition(State::verifying(lease.take(), std::mem::take(id)))
            }
            Action::AwaitReceipt(confirmed) if id == confirmed && active.sending => {
                context.result = Ok(true);
                Transition(State::awaiting_receipt(lease.take(), std::mem::take(id)))
            }
            Action::Progress(complete) => {
                if *complete
                    || active
                        .last_progress
                        .is_none_or(|at| at.elapsed() >= Duration::from_millis(250))
                {
                    active.last_progress = Some(Instant::now());
                    context.result = Ok(true);
                }
                Handled
            }
            _ => Super,
        }
    }

    #[state(
        superstate = "active",
        local_storage("lease: Option<Lease>", "id: String")
    )]
    fn verifying(lease: &mut Option<Lease>, context: &mut Context<'_>) -> Outcome<State> {
        match context.action {
            Action::Saved => {
                let mut lease = lease.take().expect("verified file power lease");
                if lease.batch_remaining > 1 {
                    lease.batch_remaining -= 1;
                    lease.last_progress = None;
                    context.result = Ok(true);
                    Transition(State::awaiting_batch_file(Some(lease)))
                } else {
                    Transition(State::idle())
                }
            }
            _ => Super,
        }
    }

    #[state(superstate = "active", local_storage("id: String"))]
    fn awaiting_receipt(lease: &mut Option<Lease>, context: &mut Context<'_>) -> Outcome<State> {
        match context.action {
            Action::NextFile => {
                if let Some(mut lease) = lease.take() {
                    lease.last_progress = None;
                    Transition(State::sending(Some(lease)))
                } else {
                    Handled
                }
            }
            _ => Super,
        }
    }

    #[superstate(superstate = "available")]
    fn active(lease: &mut Option<Lease>, context: &mut Context<'_>) -> Outcome<State> {
        let lease = lease.as_mut().expect("active file power lease");
        match context.action {
            Action::NextFile => {
                lease.last_progress = None;
                Handled
            }
            Action::Renew(power) => {
                if lease.started.elapsed() >= Duration::from_secs(10 * 60)
                    && let Ok(guard) = power.acquire_transfer(TRANSFER_BUDGET)
                {
                    lease.guard = TransferGuard::Real { _guard: guard };
                    lease.started = Instant::now();
                }
                Handled
            }
            _ => Super,
        }
    }

    #[superstate]
    fn available(context: &mut Context<'_>) -> Outcome<State> {
        match &mut context.action {
            Action::Finished(deferred) => deferred.take().map_or_else(
                || Transition(State::idle()),
                |lease| Transition(State::sending(Some(lease))),
            ),
            Action::Send(..) => {
                context.result = Err(io::ErrorKind::AlreadyExists.into());
                Handled
            }
            Action::Reply(..) => {
                context.result = Err(io::ErrorKind::NotFound.into());
                Handled
            }
            _ => Handled,
        }
    }
}

pub(super) struct FileFlow {
    machine: InitializedStateMachine<Transfer>,
    deferred_send: Option<Lease>,
}

impl Default for FileFlow {
    fn default() -> Self {
        let mut context = Context {
            action: Action::Finished(None),
            result: Ok(false),
        };
        Self {
            machine: Transfer
                .uninitialized_state_machine()
                .init_with_context(&mut context),
            deferred_send: None,
        }
    }
}

impl FileFlow {
    pub fn busy(&self) -> bool {
        !matches!(self.machine.state(), State::Idle {})
    }

    pub fn has_lease(&self) -> bool {
        self.deferred_send.is_some()
            || matches!(
                self.machine.state(),
                State::Sending { .. }
                    | State::WaitingForApproval { .. }
                    | State::WaitingForBatchApproval { .. }
                    | State::Receiving { .. }
                    | State::AwaitingBatchFile { .. }
                    | State::OpeningPipe { .. }
                    | State::Streaming { .. }
                    | State::Verifying { .. }
                    | State::AwaitingReceipt { .. }
            )
    }

    pub fn offer_id(&self) -> Option<&str> {
        match self.machine.state() {
            State::Offered { id, .. } => Some(id),
            _ => None,
        }
    }

    pub fn batch_count(&self, outgoing: usize) -> usize {
        match self.machine.state() {
            State::Offered { batch_count, .. } => *batch_count,
            State::WaitingForBatchApproval { .. } => outgoing,
            State::AwaitingBatchFile { lease: Some(lease) } => lease.batch_remaining,
            _ => 0,
        }
    }

    pub fn stage(&self) -> Option<(&str, &'static str)> {
        match self.machine.state() {
            State::OpeningPipe { id, .. } => Some((id, "opening_pipe")),
            State::Streaming { id, .. } => Some((id, "streaming")),
            State::Verifying { id, .. } => Some((id, "verifying")),
            State::AwaitingReceipt { id, .. } => Some((id, "awaiting_receipt")),
            _ => None,
        }
    }

    pub fn waiting_for_approval(&self) -> bool {
        matches!(
            self.machine.state(),
            State::WaitingForApproval { .. } | State::WaitingForBatchApproval { .. }
        )
    }

    pub fn awaiting_batch_file(&self) -> bool {
        matches!(self.machine.state(), State::AwaitingBatchFile { .. })
    }

    pub fn rejecting(&self) -> bool {
        matches!(self.machine.state(), State::Rejecting {})
    }

    fn dispatch(&mut self, action: Action<'_>) -> io::Result<bool> {
        let mut context = Context {
            action,
            result: Ok(false),
        };
        self.machine.handle_with_context(&(), &mut context);
        context.result
    }

    pub fn send(
        &mut self,
        command: Command,
        session: &Session,
        power: &KindlePowerManager,
    ) -> io::Result<()> {
        self.dispatch(Action::Send(Some(command), session, power))
            .map(|_| ())
    }

    pub fn reply(
        &mut self,
        id: String,
        accept: bool,
        session: &Session,
        power: &KindlePowerManager,
    ) -> io::Result<()> {
        self.dispatch(Action::Reply(id, accept, session, power))
            .map(|_| ())
    }

    /// A queued local send can still start if the incoming offer finishes
    /// before the core consumes the Send command.
    pub fn offer(&mut self, id: String, batch_count: usize) -> IncomingOffer {
        let mut deferred = None;
        let accepted = self
            .dispatch(Action::Offer(Some(id), batch_count, &mut deferred))
            .unwrap_or(false);
        if !accepted {
            IncomingOffer::Ignored
        } else if deferred.is_some() {
            self.deferred_send = deferred;
            IncomingOffer::DeferredSend
        } else {
            IncomingOffer::Opened
        }
    }

    pub fn queued_send_busy(&mut self) -> bool {
        self.deferred_send.take().is_some()
    }

    pub fn receive(&mut self) -> bool {
        self.dispatch(Action::Receive).unwrap_or(false)
    }

    pub fn waiting(&mut self) -> bool {
        self.dispatch(Action::Waiting).unwrap_or(false)
    }

    pub fn waiting_for_batch(&mut self) -> bool {
        self.dispatch(Action::WaitingForBatch).unwrap_or(false)
    }

    pub fn batch_approved(&mut self) -> bool {
        self.dispatch(Action::BatchApproved).unwrap_or(false)
    }

    pub fn verify(&mut self, id: String) -> bool {
        self.dispatch(Action::Verify(id)).unwrap_or(false)
    }

    pub fn open_pipe(&mut self, id: String) -> bool {
        self.dispatch(Action::OpenPipe(Some(id))).unwrap_or(false)
    }

    pub fn stream(&mut self, id: String) -> bool {
        self.dispatch(Action::Stream(id)).unwrap_or(false)
    }

    pub fn await_receipt(&mut self, id: String) -> bool {
        self.dispatch(Action::AwaitReceipt(id)).unwrap_or(false)
    }

    pub fn finish(&mut self) {
        let deferred = self.deferred_send.take();
        let _ = self.dispatch(Action::Finished(deferred));
    }

    /// Returns whether the batch still owns the file slot.
    pub fn saved(&mut self) -> bool {
        let more = self.dispatch(Action::Saved).unwrap_or(false);
        if !more {
            self.finish();
        }
        more
    }

    pub fn next_file(&mut self) {
        let _ = self.dispatch(Action::NextFile);
    }

    pub fn progress_due(&mut self, complete: bool) -> bool {
        self.dispatch(Action::Progress(complete)).unwrap_or(false)
    }

    pub fn renew(&mut self, power: &KindlePowerManager) {
        let _ = self.dispatch(Action::Renew(power));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simulated_lease(sending: bool, batch_remaining: usize) -> Option<Lease> {
        Some(Lease {
            guard: TransferGuard::Simulated,
            started: Instant::now(),
            last_progress: None,
            sending,
            batch_remaining,
        })
    }

    fn flow(state: State) -> FileFlow {
        let mut machine = Transfer.uninitialized_state_machine();
        *machine.state_mut() = state;
        FileFlow {
            machine: machine.init_with_context(&mut Context {
                action: Action::Finished(None),
                result: Ok(false),
            }),
            deferred_send: None,
        }
    }

    #[test]
    fn batch_grant_is_required_before_opening_the_first_file() {
        let mut file = flow(State::sending(simulated_lease(true, 0)));
        assert!(!file.batch_approved());
        assert!(file.waiting_for_batch());
        assert!(file.waiting_for_approval() && file.has_lease());
        assert!(!file.open_pipe("early".into()));
        assert!(file.batch_approved());
        assert!(!file.batch_approved());
        assert!(file.open_pipe("first".into()));
        assert_eq!(file.stage(), Some(("first", "opening_pipe")));
    }

    #[test]
    fn batch_retains_the_slot_and_lease_between_saved_files() {
        let mut file = flow(State::awaiting_batch_file(simulated_lease(false, 2)));
        for (id, more) in [("first", true), ("second", false)] {
            assert!(file.awaiting_batch_file());
            assert!(file.busy() && file.has_lease());
            assert!(!file.open_pipe(id.into()));
            assert!(file.receive());
            assert!(file.open_pipe(id.into()));
            assert!(file.stream(id.into()));
            assert!(file.verify(id.into()));
            assert_eq!(file.saved(), more);
        }
        assert!(!file.busy() && !file.has_lease());
    }

    #[test]
    fn an_intervening_offer_does_not_assume_the_queued_send_failed() {
        for busy in [false, true] {
            let mut file = flow(State::sending(simulated_lease(true, 0)));
            assert!(matches!(
                file.offer("incoming".into(), 0),
                IncomingOffer::DeferredSend
            ));
            assert_eq!(file.offer_id(), Some("incoming"));
            assert!(!file.waiting());
            assert!(file.has_lease());
            if busy {
                assert!(file.queued_send_busy());
                assert!(!file.has_lease());
                assert_eq!(file.offer_id(), Some("incoming"));
            }
            file.finish();
            assert_eq!(file.waiting(), !busy);
            assert_eq!(file.has_lease(), !busy);
            file.finish();
            assert!(!file.busy());
        }
    }

    #[test]
    fn offer_occupies_slot_until_terminal_update() {
        let mut file = FileFlow::default();
        assert!(!file.busy());
        assert!(!file.progress_due(false));
        assert!(matches!(
            file.offer("first".into(), 0),
            IncomingOffer::Opened
        ));
        assert!(file.busy());
        assert_eq!(file.offer_id(), Some("first"));
        assert!(matches!(
            file.offer("later".into(), 0),
            IncomingOffer::Ignored
        ));
        assert_eq!(file.offer_id(), Some("first"));
        assert!(!file.has_lease());
        assert!(!file.progress_due(true));
        assert!(!file.open_pipe("first".into()));
        assert!(!file.stream("first".into()));
        assert!(!file.verify("first".into()));
        assert!(!file.await_receipt("first".into()));
        assert_eq!(file.stage(), None);
        file.finish();
        assert!(!file.busy());
        assert_eq!(file.offer_id(), None);
    }
}
