//! Approval covers an ordered suffix on this link only. A resumed file has
//! its own decision and cannot confer approval on any following files.
use statig::prelude::*;

pub(super) struct Batch;
pub(super) type Machine = StateMachine<Batch>;
pub(super) type Reason = &'static str;

pub(super) fn new() -> Machine {
    Batch.state_machine()
}

#[derive(Clone, Copy)]
pub(super) enum Event {
    Send,
    Prepared { count: usize, resume: bool },
    Manifest,
    Accept,
    SpaceAvailable,
    Approved,
    Offer { matches_next: bool },
    CancelRemaining { remaining: usize },
    ItemSaved { remaining: usize },
    Reconciled(Reason),
    Failed(Reason),
}

#[state_machine(
    initial = "State::idle()",
    state(derive(Clone, Copy, Debug, PartialEq, Eq)),
    visibility = "pub(super)"
)]
impl Batch {
    #[state]
    fn idle(event: &Event) -> Outcome<State> {
        match *event {
            Event::Send => Transition(State::preparing()),
            Event::Manifest => Transition(State::awaiting_approval()),
            Event::Offer { .. } => Transition(State::receiving(false)),
            _ => Super,
        }
    }

    #[superstate]
    fn active(event: &Event) -> Outcome<State> {
        match *event {
            Event::Failed("interrupted") => Transition(State::interrupted()),
            Event::Failed("cancelled") => Transition(State::cancelled()),
            Event::Failed(reason) => Transition(State::failed(reason)),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn preparing(event: &Event) -> Outcome<State> {
        match *event {
            Event::Prepared { count: 0, .. } => Transition(State::failed("bad_request")),
            Event::Prepared {
                count,
                resume: false,
            } if count > 1 => Transition(State::offering()),
            Event::Prepared { resume, .. } => Transition(State::sending(resume)),
            _ => Super,
        }
    }

    #[superstate(superstate = "active")]
    fn outbound(event: &Event) -> Outcome<State> {
        match *event {
            // A refused offer acquired no remote slot. In particular we must
            // not send file.cancel for an ID that belongs to another offer.
            Event::Failed(
                "interrupted"
                | "outcome_unknown"
                | "rejected"
                | "busy"
                | "conflict"
                | "unknown_id"
                | "resume_unavailable"
                | "no_space"
                | "unsupported_file_type"
                | "unsafe_name"
                | "too_large",
            ) => Super,
            Event::Failed(reason) => Transition(State::reconciling(reason)),
            _ => Super,
        }
    }

    #[state(superstate = "outbound")]
    fn offering(event: &Event) -> Outcome<State> {
        match event {
            Event::Approved => Transition(State::sending(false)),
            _ => Super,
        }
    }

    #[state(superstate = "outbound")]
    fn sending(resume: &bool, event: &Event) -> Outcome<State> {
        match *event {
            Event::ItemSaved { remaining: 0 } => Transition(State::completed()),
            Event::ItemSaved { remaining } if *resume && remaining > 1 => {
                Transition(State::offering())
            }
            Event::ItemSaved { .. } => Transition(State::sending(false)),
            _ => Super,
        }
    }

    #[state(local_storage("reason: Reason"))]
    fn reconciling(event: &Event) -> Outcome<State> {
        match *event {
            Event::Reconciled("cancelled") => Transition(State::cancelled()),
            Event::Reconciled(reason) => Transition(State::failed(reason)),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn awaiting_approval(event: &Event) -> Outcome<State> {
        match event {
            Event::Accept => Transition(State::checking_space()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn checking_space(event: &Event) -> Outcome<State> {
        match event {
            Event::SpaceAvailable => Transition(State::approved()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn approved(event: &Event) -> Outcome<State> {
        match event {
            Event::Offer { matches_next: true } => Transition(State::receiving(true)),
            Event::Offer {
                matches_next: false,
            } => Transition(State::failed("mismatch")),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn receiving(approved: &bool, event: &Event) -> Outcome<State> {
        match event {
            Event::ItemSaved { remaining: 0 } => Transition(State::completed()),
            Event::ItemSaved { .. } if *approved => Transition(State::approved()),
            Event::CancelRemaining { remaining } if *approved && *remaining > 0 => {
                Transition(State::finishing_cancelled_batch())
            }
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn finishing_cancelled_batch(event: &Event) -> Outcome<State> {
        match event {
            Event::ItemSaved { .. } => Transition(State::cancelled()),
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
    #[state]
    fn cancelled() -> Outcome<State> {
        Handled
    }
    #[state(local_storage("reason: Reason"))]
    fn failed() -> Outcome<State> {
        Handled
    }
}
