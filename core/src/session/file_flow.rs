//! One item. Only a validated saved response to a resume, or a receipt with
//! reverse FIN, completes a sender. Publication completes a receiver.
use statig::prelude::*;

pub(super) struct Transfer;
pub(super) type Machine = StateMachine<Transfer>;
pub(super) type Reason = &'static str;
pub(super) fn new() -> Machine {
    Transfer.state_machine()
}

#[derive(Clone, Copy)]
pub(super) enum Event {
    Send { resume: bool },
    Receive { approved: bool },
    Accept,
    AlreadySaved,
    Staged,
    PipeArrived,
    PipeReady,
    DataFinished,
    FinSent,
    Published,
    CancelPending,
    Receipt,
    Failed(Reason),
}

#[state_machine(
    initial = "State::idle()",
    state(derive(Clone, Copy, Debug, PartialEq, Eq)),
    visibility = "pub(super)"
)]
impl Transfer {
    #[state]
    fn idle(event: &Event) -> Outcome<State> {
        match *event {
            Event::Send { resume } => Transition(State::offering(resume)),
            Event::Receive { approved: true } => Transition(State::staging()),
            Event::Receive { approved: false } => Transition(State::awaiting_approval()),
            _ => Super,
        }
    }

    #[superstate]
    fn active(event: &Event) -> Outcome<State> {
        match *event {
            Event::Failed("cancelled") => Transition(State::cancelled(false)),
            Event::Failed("interrupted") => Transition(State::interrupted()),
            Event::Failed(reason) => Transition(State::failed(reason, false)),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn offering(resume: &bool, event: &Event) -> Outcome<State> {
        match *event {
            Event::Accept => Transition(State::opening_pipe(*resume)),
            Event::AlreadySaved if *resume => Transition(State::completed()),
            // A lost reply to a resume may conceal an earlier commit.
            Event::Failed(reason @ ("expired" | "io")) if *resume => {
                Transition(State::failed(reason, true))
            }
            _ => Super,
        }
    }

    #[state(superstate = "active", local_storage("resume: bool"))]
    fn opening_pipe(event: &Event) -> Outcome<State> {
        match event {
            Event::PipeReady => Transition(State::sending()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn sending(event: &Event) -> Outcome<State> {
        match event {
            Event::DataFinished => Transition(State::finishing()),
            _ => Super,
        }
    }

    // Once finish is submitted the peer may see FIN even if our write fails.
    // Before this boundary, dropping an unfinished pipe aborts the stream.
    #[superstate(superstate = "active")]
    fn confirming(event: &Event) -> Outcome<State> {
        match *event {
            Event::Failed("interrupted") => Super,
            Event::Failed("cancelled") => Transition(State::cancelled(true)),
            Event::Failed(reason) => Transition(State::failed(reason, true)),
            _ => Super,
        }
    }

    #[state(superstate = "confirming")]
    fn finishing(event: &Event) -> Outcome<State> {
        match event {
            Event::FinSent => Transition(State::awaiting_receipt()),
            _ => Super,
        }
    }

    #[state(superstate = "confirming")]
    fn awaiting_receipt(event: &Event) -> Outcome<State> {
        match event {
            Event::Receipt => Transition(State::completed()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn awaiting_approval(event: &Event) -> Outcome<State> {
        match event {
            Event::Accept => Transition(State::staging()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn staging(event: &Event) -> Outcome<State> {
        match event {
            Event::Staged => Transition(State::waiting_for_pipe()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn waiting_for_pipe(event: &Event) -> Outcome<State> {
        match event {
            Event::PipeArrived => Transition(State::accepting_pipe()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn accepting_pipe(event: &Event) -> Outcome<State> {
        match event {
            Event::PipeReady => Transition(State::receiving()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn receiving(event: &Event) -> Outcome<State> {
        match event {
            Event::DataFinished => Transition(State::verifying()),
            Event::CancelPending => Transition(State::cancelling()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn verifying(event: &Event) -> Outcome<State> {
        match event {
            Event::Published => Transition(State::completed()),
            Event::CancelPending => Transition(State::cancelling()),
            _ => Super,
        }
    }

    // Return the pipe for the cancelled receipt, or let the guarded
    // publisher release its private copy under the verification budget.
    #[state]
    fn cancelling(event: &Event) -> Outcome<State> {
        match event {
            Event::Failed(_) => Transition(State::cancelled(false)),
            _ => Super,
        }
    }

    #[state]
    fn completed() -> Outcome<State> {
        Handled
    }
    #[state]
    fn interrupted() -> Outcome<State> {
        Handled
    }
    #[state(local_storage("after_fin: bool"))]
    fn cancelled() -> Outcome<State> {
        Handled
    }
    #[state(local_storage("reason: Reason", "may_have_saved: bool"))]
    fn failed() -> Outcome<State> {
        Handled
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OnLoss {
    Cancel,
    Interrupt,
    FlushPrefix,
    FinishPublication,
}

impl State {
    pub(super) fn may_have_saved(self) -> bool {
        matches!(
            self,
            Self::Finishing {}
                | Self::AwaitingReceipt {}
                | Self::Offering { resume: true }
                | Self::Cancelled { after_fin: true }
                | Self::Failed {
                    may_have_saved: true,
                    ..
                }
        )
    }

    // Control closure is definitive. A pending pipe write may never wake up.
    // Only a local write or publication can still contribute to recovery.
    pub(super) fn on_loss(self) -> OnLoss {
        match self {
            Self::OpeningPipe { .. }
            | Self::WaitingForPipe {}
            | Self::AcceptingPipe {}
            | Self::Sending {}
            | Self::Finishing {}
            | Self::AwaitingReceipt {} => OnLoss::Interrupt,
            Self::Receiving {} => OnLoss::FlushPrefix,
            Self::Verifying {} => OnLoss::FinishPublication,
            _ => OnLoss::Cancel,
        }
    }
}
