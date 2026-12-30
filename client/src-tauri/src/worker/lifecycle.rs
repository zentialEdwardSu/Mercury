use super::{BTreeMap, Duration, Model, PeerRuntime, Result, Round, Shared, Transport, rows};
use crate::host::{Code, Metrics};
use statig::prelude::*;

const RETRY_DELAYS: [u64; 3] = [1, 2, 4];

#[derive(Clone)]
pub(super) struct RoundExit {
    pub(super) result: Result<()>,
    pub(super) established: bool,
    pub(super) cleanup_ok: bool,
}

pub(super) enum Event {
    RoundEnded {
        exit: RoundExit,
        attempts: Option<u8>,
        cancelled: bool,
    },
    RetryElapsed,
    RetryCancelled,
    Finalized,
    DelayElapsed,
    Stop,
}

pub(super) struct Lifecycle;

#[state_machine(initial = "State::running_round()")]
impl Lifecycle {
    #[state(superstate = "running")]
    fn running_round(event: &Event) -> Outcome<State> {
        let Event::RoundEnded {
            exit,
            attempts,
            cancelled,
        } = event
        else {
            return Super;
        };
        // Once a link has been established, hard failures are terminal. The
        // exchange keeps a retry token only after a recoverable interruption.
        let can_retry = exit.cleanup_ok && (!exit.established || exit.result.is_ok());
        if can_retry
            && !cancelled
            && let Some(delay) = attempts.and_then(|n| RETRY_DELAYS.get(n as usize))
        {
            return Transition(State::Backoff {
                exit: exit.clone(),
                delay: Duration::from_secs(*delay),
            });
        }
        Transition(State::finalizing(exit.clone(), can_retry))
    }

    #[state(superstate = "running", local_storage("delay: Duration"))]
    fn backoff(event: &Event, exit: &RoundExit) -> Outcome<State> {
        match event {
            Event::RetryElapsed => Transition(State::running_round()),
            Event::RetryCancelled => Transition(State::finalizing(exit.clone(), true)),
            _ => Super,
        }
    }

    #[state(superstate = "running", local_storage("can_retry: bool"))]
    fn finalizing(event: &Event, exit: &RoundExit) -> Outcome<State> {
        match event {
            Event::Finalized if exit.result.is_err() => Transition(State::discovery_delay()),
            Event::Finalized => Transition(State::running_round()),
            _ => Super,
        }
    }

    #[state(superstate = "running")]
    fn discovery_delay(event: &Event) -> Outcome<State> {
        match event {
            Event::DelayElapsed => Transition(State::running_round()),
            _ => Super,
        }
    }

    #[superstate]
    fn running(event: &Event) -> Outcome<State> {
        match event {
            Event::Stop => Transition(State::stopped()),
            _ => Handled,
        }
    }

    #[state]
    fn stopped() -> Outcome<State> {
        Handled
    }
}

pub(super) fn run(ui: &Shared, runtime: &PeerRuntime, transport: &Transport) {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .build()
        .expect("runtime");
    rows(&mut ui.lock().unwrap(), runtime, &BTreeMap::new());
    let timer_ui = ui.clone();
    executor.spawn(async move {
        let mut changed = timer_ui.lock().unwrap().changed.subscribe();
        loop {
            let deadline = {
                let mut m = timer_ui.lock().unwrap();
                if m.stopping {
                    break;
                }
                m.retire_expired();
                m.schedule();
                m.queue
                    .iter()
                    .flat_map(|op| [op.expires, op.ready])
                    .flatten()
                    .chain(m.expires)
                    .filter(|at| *at > std::time::Instant::now())
                    .min()
            };
            tokio::select! {
                _=changed.changed()=>{},
                _=super::wait_until(deadline)=>{},
            }
        }
    });
    let mut machine = Lifecycle.state_machine();
    loop {
        let event = match machine.state() {
            State::RunningRound {} => run_round(ui, runtime, transport, &executor),
            State::Backoff { delay, .. } => backoff(ui, *delay),
            State::Finalizing { exit, can_retry } => finalize(ui, runtime, exit, *can_retry),
            State::DiscoveryDelay {} => discovery_delay(ui),
            State::Stopped {} => {
                // Keep the executor alive through station restoration and
                // publication, even when the last window has already closed.
                let mut m = ui.lock().unwrap();
                while !m.live.is_empty() {
                    let wake = m.wake_blocking.clone();
                    m = wake.wait(m).unwrap();
                }
                return;
            }
        };
        machine.handle(&event);
    }
}

async fn finish_forgets(ui: &Shared, runtime: &PeerRuntime) -> Result<()> {
    let queue = ui.lock().unwrap().forget.clone();
    for pin in queue.confirmed() {
        let id = hex::encode(pin);
        runtime.revoke(pin).await.map_err(super::err)?;
        let mut m = ui.lock().unwrap();
        m.recovery.forget(pin);
        m.queue.retain(|op| op.target != id);
        queue.finish(pin).map_err(super::err)?;
        m.preferences.remove(&id);
        m.last_seen.remove(&id);
        if m.reconnect.as_ref().is_some_and(|retry| retry.id == id) {
            m.reconnect = None;
        }
        if m.request.as_ref().is_some_and(|(target, _)| *target == id) {
            m.request = None;
        }
        m.error = Some("unpaired".into());
        rows(&mut m, runtime, &BTreeMap::new());
        m.notify_view();
    }
    Ok(())
}

fn run_round(
    ui: &Shared,
    runtime: &PeerRuntime,
    transport: &Transport,
    executor: &tokio::runtime::Runtime,
) -> Event {
    let (foreground, name) = {
        let mut m = ui.lock().unwrap();
        if m.installing {
            let wake = m.wake_blocking.clone();
            m = wake.wait_while(m, |m| m.installing && !m.stopping).unwrap();
        }
        if m.stopping {
            return Event::Stop;
        }
        m.restart = false;
        (m.foreground, m.draft.name.clone())
    };
    let mut round = Round {
        paths: Default::default(),
        #[cfg(target_os = "android")]
        app: &transport.app,
        ui,
        runtime,
        foreground,
        name,
        established: false,
        cleanup_ok: true,
        handoff: None,
        has_rfcomm: false,
        ble_unavailable: std::sync::Arc::default(),
        session_paths: None,
    };
    let result = executor.block_on(async {
        finish_forgets(ui, runtime).await?;
        let result = transport.round(&mut round).await;
        finish_forgets(ui, runtime).await?;
        result
    });
    let mut m = ui.lock().unwrap();
    let result = if m.waiting_direct
        && !m.cancel
        && !m.stopping
        && round.cleanup_ok
        && !round.established
        && !m.current.expired()
    {
        m.defer_direct();
        Ok(())
    } else {
        result
    };
    if m.reconnect.is_some()
        && !m.cancel
        && !m.stopping
        && round.cleanup_ok
        && !m.current.expired()
        && !round.established
    {
        let retry = std::mem::replace(&mut m.current, crate::host::Operation::idle());
        let manual = retry.reconnect.as_ref().is_some_and(|r| r.manual);
        m.retry_job(retry, manual);
    }
    Event::RoundEnded {
        exit: RoundExit {
            result,
            established: round.established,
            cleanup_ok: round.cleanup_ok,
        },
        attempts: m
            .reconnect
            .as_ref()
            .filter(|retry| !retry.manual)
            .map(|retry| retry.attempts),
        cancelled: m.cancel || m.stopping,
    }
}

// The FSM has authorized one attempt for the original peer and queue snapshot.
pub(super) fn begin_retry(m: &mut Model) {
    let pending = m.reconnect.as_mut().expect("authorized retry");
    pending.attempts += 1;
    let attempt = pending.attempts;
    m.request = Some((pending.id.clone(), true));
    m.journal.record(
        Code::Recovery,
        Metrics {
            attempt: Some(attempt),
            ..Default::default()
        },
    );
    m.busy = true;
    m.stage = "reconnecting";
    m.error = None;
    m.notify_view();
}

fn backoff(ui: &Shared, delay: Duration) -> Event {
    let mut m = ui.lock().unwrap();
    if m.cancel || m.stopping {
        return Event::RetryCancelled;
    }
    begin_retry(&mut m);
    let wake = m.wake_blocking.clone();
    let (m, _) = wake
        .wait_timeout_while(m, delay, |m| !m.cancel && !m.stopping)
        .unwrap();
    if m.cancel || m.stopping {
        Event::RetryCancelled
    } else {
        Event::RetryElapsed
    }
}

fn finalize(ui: &Shared, runtime: &PeerRuntime, exit: &RoundExit, can_retry: bool) -> Event {
    let mut m = ui.lock().unwrap();
    let previous_error = m.error.clone();
    let was_busy = m.busy;
    let previous_stage = m.stage;
    let cleared_transfer = m.active.is_some() || m.prompt.is_some();
    let exhausted = m.reconnect.take().is_some();
    if let Err(error) = &exit.result
        && !m.cancel
    {
        if !error.contains("no discovery sources available") {
            m.error = Some(error.clone());
        } else if m.error.is_none() {
            m.error = Some("restoring_discovery".into());
        }
    }
    if m.request.is_none()
        && let Some(a) = m.active.take()
    {
        if let Err(reason) = &exit.result {
            m.retain_failure(&a, reason);
        }
        let status = if m.cancel { "cancelled" } else { "incomplete" };
        m.history(
            a["name"].as_str().unwrap_or_default(),
            a["size"].as_u64().unwrap_or_default(),
            a["peer"].as_str().unwrap_or_default(),
            a["incoming"] == true,
            status,
        );
    }
    if exhausted && !m.cancel && can_retry {
        m.journal.note(Code::Exhausted);
        m.error = Some("reconnect_failed".into());
    }
    if !exit.cleanup_ok {
        m.journal.note(Code::Cleanup);
    } else if exit.established {
        m.journal.note(Code::Closed);
    }
    if let Err(error) = &exit.result {
        let code = match error.as_str() {
            "identity_changed" => Some(Code::Identity),
            "device_offline" => Some(Code::Offline),
            "check_version" => Some(Code::Version),
            "no_network" => Some(Code::NoNetwork),
            _ if !exit.established && was_busy && !m.cancel => Some(Code::ConnectFailed),
            _ => None,
        };
        if let Some(c) = code {
            m.journal.note(c);
        }
    }
    if m.request.is_none() {
        m.journal.end();
    }
    m.prompt_generation += 1;
    m.prompt = None;
    m.response = None;
    // An established session has already consumed its request. A send queued
    // while that session drains still belongs to the next round.
    if (exit.result.is_err() && !exit.established) || exhausted || m.cancel {
        m.request = None;
    }
    if m.stopping {
        return Event::Stop;
    }
    m.cancel = false;
    m.closing = false;
    m.busy = m.request.is_some();
    m.stage = "discovering";
    if m.request.is_none() {
        let retired = std::mem::replace(&mut m.current, crate::host::Operation::idle());
        m.partial(retired);
    }
    rows(&mut m, runtime, &BTreeMap::new());
    m.schedule();
    if cleared_transfer
        || m.busy != was_busy
        || m.stage != previous_stage
        || m.error != previous_error
    {
        m.notify_view();
    }
    Event::Finalized
}

fn discovery_delay(ui: &Shared) -> Event {
    let m = ui.lock().unwrap();
    let wake = m.wake_blocking.clone();
    let (m, _) = wake
        .wait_timeout_while(m, Duration::from_millis(350), |m| {
            !m.stopping && !m.cancel && !m.restart && m.request.is_none()
        })
        .unwrap();
    if m.stopping {
        Event::Stop
    } else {
        Event::DelayElapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn forget_keeps_pin_until_confirmed_and_clears_only_that_devices_preferences() {
        use mercury_core::{Config, ForgetQueue, Session};
        use serde_json::json;
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let runtime = PeerRuntime::open(root.join("pc")).unwrap();
        let phone = PeerRuntime::open(root.join("phone")).unwrap();
        let mut host = phone
            .host_quic("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let invitation = host.open_invitation().unwrap();
        let local = runtime
            .client()
            .pair(host.local_addr(), invitation.code())
            .await
            .unwrap();
        let remote = host.accept().await.unwrap();
        let pin = phone.peer_id();
        let id = hex::encode(pin);
        let mut m = Model::load_named(root, "PC".into()).unwrap();
        rows(&mut m, &runtime, &BTreeMap::new());
        m.act("auto", json!({"id":id,"value":true}), &runtime)
            .unwrap();
        m.preferences.entry("other".into()).or_default().automatic = true;
        m.act("forget", json!({"id":id}), &runtime).unwrap();
        assert!(runtime.is_pinned(pin));
        assert!(m.peers[0]["forgetPending"] == true && m.peers[0]["auto"] == false);
        assert!(
            m.act("auto", json!({"id":id,"value":true}), &runtime)
                .is_err()
        );
        assert_eq!(
            m.act("send", json!({"id":id}), &runtime).unwrap_err(),
            "forget_pending"
        );
        let queue = m.forget.clone();
        let ui = Arc::new(Mutex::new(m));
        finish_forgets(&ui, &runtime).await.unwrap();
        assert!(runtime.is_pinned(pin));

        let recipient = ForgetQueue::open(&root.join("phone")).unwrap();
        let config = |platform: &str| Config {
            platform: platform.into(),
            network: "auto".into(),
            central: platform == "android",
            nonce: [0; 4],
            remote: None,
            inbox: root.join("inbox"),
            kindle: false,
            disrupted: false,
        };
        let (a, b) = tokio::join!(
            Session::start_managed(local, config("windows"), None, None, &queue),
            Session::start_managed(remote, config("android"), None, None, &recipient),
        );
        assert!(a.unwrap().is_none() && b.unwrap().is_none());
        finish_forgets(&ui, &runtime).await.unwrap();
        assert!(!runtime.is_pinned(pin));
        let m = ui.lock().unwrap();
        assert!(m.peers.is_empty() && !m.forget.pending(pin));
        assert!(!m.preferences.contains_key(&id) && m.preferences["other"].automatic);
    }

    #[test]
    fn failed_cleanup_and_established_hard_failure_block_redial() {
        for exit in [
            RoundExit {
                result: Ok(()),
                established: true,
                cleanup_ok: false,
            },
            RoundExit {
                result: Err("bad identity".into()),
                established: true,
                cleanup_ok: true,
            },
        ] {
            let mut machine = Lifecycle.state_machine();
            machine.handle(&Event::RoundEnded {
                exit,
                attempts: Some(0),
                cancelled: false,
            });
            assert!(matches!(
                machine.state(),
                State::Finalizing {
                    can_retry: false,
                    ..
                }
            ));
        }
    }

    #[test]
    fn late_cleanup_failure_preserves_the_next_send_and_restores_discovery_stage() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = PeerRuntime::open(temp.path().join("runtime")).unwrap();
        let mut model = Model::load_named(temp.path(), "test".into()).unwrap();
        model.stage = "connecting";
        model.begin_operation();
        let operation = model.operation_id.clone();
        model.request = Some(("next-peer".into(), true));
        let ui = std::sync::Arc::new(std::sync::Mutex::new(model));
        let exit = RoundExit {
            result: Err("Network recovery failed".into()),
            established: true,
            cleanup_ok: false,
        };
        assert!(matches!(
            finalize(&ui, &runtime, &exit, false),
            Event::Finalized
        ));
        let model = ui.lock().unwrap();
        assert_eq!(model.request, Some(("next-peer".into(), true)));
        assert_eq!(model.operation_id, operation);
        assert_eq!(model.stage, "discovering");
        assert_eq!(model.error.as_deref(), Some("Network recovery failed"));
        assert!(model.busy);
    }
}
