//! One authenticated peer owns at most one exchange, including the gaps between
//! approved files. The host owns discovery and dialing before this machine.
use statig::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

pub(super) struct Link {
    violations: Arc<AtomicU8>,
}

pub(super) type Machine = StateMachine<Link>;

pub(super) fn new(violations: Arc<AtomicU8>) -> Machine {
    Link { violations }.state_machine()
}

pub(super) enum Event {
    Authenticated,
    Begin,
    Finished,
    Violation,
    IdleExpired,
    Lost { recoverable: bool },
    Stop,
    Drained,
}

#[state_machine(
    initial = "State::authenticating()",
    state(derive(Clone, Copy, Debug, PartialEq, Eq)),
    visibility = "pub(super)"
)]
impl Link {
    #[state]
    fn authenticating(event: &Event) -> Outcome<State> {
        match event {
            Event::Authenticated => Transition(State::ready()),
            Event::Stop => Transition(State::closing()),
            _ => Super,
        }
    }

    #[superstate]
    fn online(&mut self, event: &Event) -> Outcome<State> {
        match event {
            Event::Violation => {
                if self.violations.fetch_add(1, Ordering::Relaxed) >= 2 {
                    Transition(State::closing())
                } else {
                    Handled
                }
            }
            Event::Lost { .. } | Event::Stop => Transition(State::closing()),
            _ => Super,
        }
    }

    #[state(superstate = "online")]
    fn ready(event: &Event) -> Outcome<State> {
        match event {
            Event::Begin => Transition(State::exchanging()),
            Event::IdleExpired => Transition(State::closing()),
            _ => Super,
        }
    }

    #[state(superstate = "online")]
    fn exchanging(event: &Event) -> Outcome<State> {
        match event {
            Event::Finished => Transition(State::ready()),
            Event::Lost { recoverable: true } => Transition(State::recovering()),
            _ => Super,
        }
    }

    // Drain the accepted item's last write or commit. No new work is admitted.
    #[state]
    fn recovering(event: &Event) -> Outcome<State> {
        match event {
            Event::Finished | Event::Stop => Transition(State::closing()),
            _ => Super,
        }
    }

    #[state]
    fn closing(event: &Event) -> Outcome<State> {
        match event {
            Event::Drained => Transition(State::closed()),
            _ => Super,
        }
    }

    #[state]
    fn closed() -> Outcome<State> {
        Handled
    }
}
