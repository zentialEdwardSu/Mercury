//! Discovery, handoff, and the authenticated session share one radio lifecycle.
//! The app runs async effects between transitions so it can await confirmed
//! cleanup before starting a new discovery round.
use super::{
    connection::{ConnectEvent, Connecting, Link},
    discovery::Scan,
    file_flow::FileFlow,
};
use crate::ipc::Pin;
use mercury_core::Update;
use peer_runtime::{DiscoveryEvent, Error};
use statig::prelude::*;
use std::{future::pending, io, time::Instant};
use zeroize::Zeroizing;

pub(super) enum Input {
    Discovery(Result<DiscoveryEvent, Error>),
    Connecting(Option<ConnectEvent>),
    Connected(Option<Update>),
    PresenceChanged,
    LanLost,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconfirmed_cleanup_blocks_new_discovery_and_handoff() {
        let mut lifecycle = Lifecycle.uninitialized_state_machine();
        *lifecycle.state_mut() = State::closing();
        let mut radio = Radio(lifecycle.init_with_context(&mut Event::Released(true)));
        assert!(!radio.idle());
        radio.released(false);
        assert!(radio.blocked());
        assert!(radio.select().is_err());
        assert!(radio.finish_handoff().is_err());
        radio.released(true);
        assert!(radio.blocked());
    }

    #[test]
    fn cancellation_drops_prompt_and_ignores_late_pin_events() {
        let mut lifecycle = Lifecycle.uninitialized_state_machine();
        *lifecycle.state_mut() = State::connecting(None);
        let mut radio = Radio(lifecycle.init_with_context(&mut Event::Released(true)));
        let until = Instant::now() + std::time::Duration::from_secs(30);
        assert!(radio.prompt(Prompt::Enter(until)));
        assert!(matches!(
            radio.handoff_stage(),
            Some(HandoffStage::Pairing(_))
        ));
        radio.cancel_handoff();
        assert!(matches!(
            radio.handoff_stage(),
            Some(HandoffStage::Cancelling)
        ));
        assert!(!radio.prompt(Prompt::Display(Zeroizing::new(*b"123456"), until)));
        let pin = serde_json::from_str(r#""123456""#).unwrap();
        assert!(radio.pin(pin).is_err());
        assert!(matches!(
            radio.handoff_stage(),
            Some(HandoffStage::Cancelling)
        ));
    }

    #[test]
    fn hardware_loss_holds_radio_until_session_close() {
        let mut lifecycle = Lifecycle.uninitialized_state_machine();
        *lifecycle.state_mut() = State::linked(None);
        let mut radio = Radio(lifecycle.init_with_context(&mut Event::Released(true)));
        radio.lose_link();
        assert!(radio.draining());
        assert!(!radio.idle());
        assert!(radio.select().is_err());
        radio.released(true);
        assert!(radio.draining());
        radio.close();
        assert!(!radio.idle());
        radio.released(true);
        assert!(radio.idle());
    }
}

pub(super) struct Handoff {
    pub worker: Connecting,
    pub resume: Option<peer_runtime::PeerId>,
    pub name: Option<String>,
    pub operation: u64,
}

pub(super) enum Prompt {
    Enter(Instant),
    Display(Zeroizing<[u8; 6]>, Instant),
}

pub(super) enum HandoffStage<'a> {
    Connecting,
    Pairing(&'a Prompt),
    Cancelling,
}

pub(super) struct Connected {
    pub link: Box<Link>,
    pub file: FileFlow,
    pub release_when_idle: bool,
}

pub(super) enum Resource {
    Scan(Box<Scan>),
    Handoff(Handoff),
    Link(Connected),
}

enum Event {
    ScanOpened(Option<Scan>),
    Select(Option<Scan>),
    HandoffOpened(Option<Handoff>),
    Prompt(Option<Prompt>),
    Pin(Option<Pin>, io::Result<()>),
    CancelHandoff,
    HandoffFinished(Option<Handoff>),
    LinkOpened(Option<Box<Link>>),
    LinkLost,
    Close(Option<Resource>),
    Released(bool),
}

struct Lifecycle;

#[state_machine(initial = "State::idle()")]
impl Lifecycle {
    #[state]
    fn idle(context: &mut Event) -> Outcome<State> {
        match context {
            Event::ScanOpened(scan) => Transition(State::scanning(scan.take())),
            _ => Handled,
        }
    }

    #[state]
    fn scanning(scan: &mut Option<Scan>, context: &mut Event) -> Outcome<State> {
        match context {
            Event::Select(selected) => {
                *selected = scan.take();
                Transition(State::opening_handoff())
            }
            Event::Close(resource) => {
                *resource = scan.take().map(Box::new).map(Resource::Scan);
                Transition(State::closing())
            }
            _ => Handled,
        }
    }

    #[state]
    fn opening_handoff(context: &mut Event) -> Outcome<State> {
        match context {
            Event::HandoffOpened(handoff) => Transition(State::connecting(handoff.take())),
            Event::ScanOpened(scan) => Transition(State::scanning(scan.take())),
            _ => Handled,
        }
    }

    #[state(superstate = "handoff_in_flight")]
    fn connecting(handoff: &mut Option<Handoff>, context: &mut Event) -> Outcome<State> {
        match context {
            Event::Prompt(prompt) => Transition(State::pairing(handoff.take(), prompt.take())),
            _ => Super,
        }
    }

    #[state(superstate = "handoff_in_flight")]
    fn pairing(
        handoff: &mut Option<Handoff>,
        prompt: &Option<Prompt>,
        context: &mut Event,
    ) -> Outcome<State> {
        match context {
            Event::Pin(code, result) if matches!(prompt, Some(Prompt::Enter(until)) if *until > Instant::now()) =>
            {
                let in_flight = handoff.as_mut().expect("waiting for PIN on this handoff");
                *result = in_flight.worker.code(code.take().expect("entered PIN"));
                if result.is_ok() {
                    Transition(State::connecting(handoff.take()))
                } else {
                    Handled
                }
            }
            _ => Super,
        }
    }

    #[state(
        superstate = "handoff_in_flight",
        local_storage("handoff: Option<Handoff>")
    )]
    fn cancelling() -> Outcome<State> {
        Super
    }

    #[superstate]
    fn handoff_in_flight(handoff: &mut Option<Handoff>, context: &mut Event) -> Outcome<State> {
        match context {
            Event::CancelHandoff => {
                if let Some(handoff) = handoff.as_ref() {
                    handoff.worker.cancel();
                }
                Transition(State::cancelling(handoff.take()))
            }
            Event::HandoffFinished(finished) => {
                *finished = handoff.take();
                Transition(State::finishing_handoff())
            }
            Event::Close(resource) => {
                *resource = handoff.take().map(Resource::Handoff);
                Transition(State::closing())
            }
            _ => Handled,
        }
    }

    #[state(superstate = "releasing")]
    fn finishing_handoff(context: &mut Event) -> Outcome<State> {
        match context {
            Event::LinkOpened(link) => {
                Transition(State::linked(link.take().map(|link| Connected {
                    link,
                    file: FileFlow::default(),
                    release_when_idle: false,
                })))
            }
            _ => Super,
        }
    }

    #[state(superstate = "session_owned")]
    fn linked(connection: &mut Option<Connected>, context: &mut Event) -> Outcome<State> {
        match context {
            Event::LinkLost => {
                if let Some(connected) = connection.as_ref() {
                    connected.link.live.peer().close();
                }
                Transition(State::draining(connection.take()))
            }
            _ => Super,
        }
    }

    #[state(
        superstate = "session_owned",
        local_storage("connection: Option<Connected>")
    )]
    fn draining() -> Outcome<State> {
        Super
    }

    #[superstate]
    fn session_owned(connection: &mut Option<Connected>, context: &mut Event) -> Outcome<State> {
        match context {
            Event::Close(resource) => {
                *resource = connection.take().map(Resource::Link);
                Transition(State::closing())
            }
            _ => Handled,
        }
    }

    #[state(superstate = "releasing")]
    fn closing() -> Outcome<State> {
        Super
    }

    #[superstate]
    fn releasing(context: &mut Event) -> Outcome<State> {
        match context {
            Event::Released(true) => Transition(State::idle()),
            Event::Released(false) => Transition(State::blocked()),
            _ => Handled,
        }
    }

    #[state]
    fn blocked() -> Outcome<State> {
        Handled
    }
}

pub(super) struct Radio(InitializedStateMachine<Lifecycle>);

impl Default for Radio {
    fn default() -> Self {
        Self(
            Lifecycle
                .uninitialized_state_machine()
                .init_with_context(&mut Event::Released(true)),
        )
    }
}

impl Radio {
    pub fn idle(&self) -> bool {
        matches!(self.0.state(), State::Idle {})
    }

    pub fn blocked(&self) -> bool {
        matches!(self.0.state(), State::Blocked {})
    }

    pub fn scan(&self) -> Option<&Scan> {
        match self.0.state() {
            State::Scanning { scan } => scan.as_ref(),
            _ => None,
        }
    }

    pub fn scan_mut(&mut self) -> Option<&mut Scan> {
        // SAFETY: borrowing the SDK handle cannot change the lifecycle state.
        match unsafe { self.0.state_mut() } {
            State::Scanning { scan } => scan.as_mut(),
            _ => None,
        }
    }

    pub fn handoff_stage(&self) -> Option<HandoffStage<'_>> {
        match self.0.state() {
            State::Connecting { .. } => Some(HandoffStage::Connecting),
            State::Pairing {
                prompt: Some(prompt),
                ..
            } => Some(HandoffStage::Pairing(prompt)),
            State::Cancelling { .. } => Some(HandoffStage::Cancelling),
            _ => None,
        }
    }

    pub fn handing_off(&self) -> bool {
        self.handoff_stage().is_some()
    }

    pub fn handoff_peer(&self) -> Option<peer_runtime::PeerId> {
        match self.0.state() {
            State::Connecting { handoff } => handoff.as_ref()?.resume,
            _ => None,
        }
    }

    pub fn handoff_operation(&self) -> Option<u64> {
        match self.0.state() {
            State::Connecting { handoff }
            | State::Pairing { handoff, .. }
            | State::Cancelling { handoff } => handoff.as_ref().map(|handoff| handoff.operation),
            _ => None,
        }
    }

    pub fn prompt(&mut self, prompt: Prompt) -> bool {
        let mut event = Event::Prompt(Some(prompt));
        self.0.handle_with_context(&(), &mut event);
        matches!(event, Event::Prompt(None))
    }

    pub fn cancel_handoff(&mut self) {
        self.0.handle_with_context(&(), &mut Event::CancelHandoff);
    }

    pub fn pin(&mut self, pin: Pin) -> io::Result<()> {
        let mut event = Event::Pin(Some(pin), Err(io::ErrorKind::NotConnected.into()));
        self.0.handle_with_context(&(), &mut event);
        match event {
            Event::Pin(_, result) => result,
            _ => unreachable!(),
        }
    }

    pub fn connected(&self) -> Option<&Connected> {
        match self.0.state() {
            State::Linked { connection } | State::Draining { connection } => connection.as_ref(),
            _ => None,
        }
    }

    pub fn connected_mut(&mut self) -> Option<&mut Connected> {
        // SAFETY: the active link and its file flow cannot replace the radio state.
        match unsafe { self.0.state_mut() } {
            State::Linked { connection } | State::Draining { connection } => connection.as_mut(),
            _ => None,
        }
    }

    pub fn draining(&self) -> bool {
        matches!(self.0.state(), State::Draining { .. })
    }

    pub fn lose_link(&mut self) {
        self.0.handle_with_context(&(), &mut Event::LinkLost);
    }

    pub fn send_scan(&mut self, scan: Scan) {
        assert!(matches!(
            self.0.state(),
            State::Idle {} | State::OpeningHandoff {}
        ));
        self.0
            .handle_with_context(&(), &mut Event::ScanOpened(Some(scan)));
    }

    pub fn select(&mut self) -> io::Result<Scan> {
        let mut event = Event::Select(None);
        self.0.handle_with_context(&(), &mut event);
        match event {
            Event::Select(Some(scan)) => Ok(scan),
            _ => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    pub fn send_handoff(&mut self, handoff: Handoff) {
        assert!(matches!(self.0.state(), State::OpeningHandoff {}));
        self.0
            .handle_with_context(&(), &mut Event::HandoffOpened(Some(handoff)));
    }

    pub fn finish_handoff(&mut self) -> io::Result<Handoff> {
        let mut event = Event::HandoffFinished(None);
        self.0.handle_with_context(&(), &mut event);
        match event {
            Event::HandoffFinished(Some(handoff)) => Ok(handoff),
            _ => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    pub fn send_link(&mut self, link: Box<Link>) {
        assert!(matches!(self.0.state(), State::FinishingHandoff {}));
        self.0
            .handle_with_context(&(), &mut Event::LinkOpened(Some(link)));
    }

    pub fn close(&mut self) -> Option<Resource> {
        let mut event = Event::Close(None);
        self.0.handle_with_context(&(), &mut event);
        match event {
            Event::Close(resource) => resource,
            _ => unreachable!(),
        }
    }

    pub fn released(&mut self, clean: bool) {
        self.0.handle_with_context(&(), &mut Event::Released(clean));
    }

    pub async fn next(&mut self) -> Input {
        // SAFETY: polling receives messages without changing any state-local
        // ownership. The app handles the resulting event after this borrow ends.
        match unsafe { self.0.state_mut() } {
            State::Scanning { scan: Some(scan) } => {
                Input::Discovery(scan.events.next_event().await)
            }
            State::Connecting {
                handoff: Some(handoff),
            }
            | State::Pairing {
                handoff: Some(handoff),
                ..
            }
            | State::Cancelling {
                handoff: Some(handoff),
            } => Input::Connecting(handoff.worker.events.recv().await),
            State::Linked {
                connection: Some(connection),
            } => {
                let link = &mut connection.link;
                let lan = link.lan.as_ref().map(|lease| lease.loss().subscribe());
                tokio::select! {
                    biased;
                    update = link.session.next() => Input::Connected(update),
                    () = async {
                        if link.advertising.changed().await.is_err() {
                            pending().await
                        }
                    } => Input::PresenceChanged,
                    () = async {
                        if let Some(mut lan) = lan
                            && lan.wait_for(|lost| *lost).await.is_ok() {
                            return;
                        }
                        pending().await
                    } => Input::LanLost,
                }
            }
            State::Draining {
                connection: Some(connection),
            } => Input::Connected(connection.link.session.next().await),
            _ => pending().await,
        }
    }
}
