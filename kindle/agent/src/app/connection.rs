use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use mercury_core::{Config, Session};
use peer_platform::{BleRole, D1Authentication, LocalInterfaceLease};
use peer_platform_kindle::KindlePowerManager;
use peer_runtime::{
    Device, Error, LinkSelection, PathKind,
    bootstrap::{HandoffSession, SpakeInvitation},
};
use tokio::{
    runtime::Runtime,
    sync::{Notify, mpsc as channel, watch},
};
use zeroize::Zeroizing;

use super::discovery::Scan;
use crate::ipc::{Network, Pin};

const CONNECT_BUDGET: Duration = Duration::from_secs(120);
const POWER_CHECK: Duration = Duration::from_millis(250);
// The pairing SDK exposes its own stop signal as a predicate.
const SDK_PIN_CHECK: Duration = Duration::from_secs(1);

enum PinInput {
    Code(Pin),
    Cancel,
}

pub(super) enum ConnectEvent {
    Pin(Instant),
    DisplayPin(Zeroizing<[u8; 6]>, Instant),
    Complete(Result<Box<Link>, HandoffError>),
}

pub(super) enum HandoffError {
    Forgotten,
    Connect(Error),
    Cleanup(Error),
}

impl From<Error> for HandoffError {
    fn from(error: Error) -> Self {
        Self::Connect(error)
    }
}

pub(super) struct Link {
    stop: tokio::sync::oneshot::Sender<()>,
    presence: tokio::task::JoinHandle<Result<(), Error>>,
    pub advertising: watch::Receiver<bool>,
    pub options: peer_runtime::DiscoveryOptions,
    pub live: HandoffSession,
    pub session: Session,
    pub lan: Option<Arc<dyn LocalInterfaceLease>>,
    pub network: Network,
    pub display_platform: &'static str,
}

impl Link {
    pub fn refresh_lan(&self) -> bool {
        self.lan.as_ref().is_none_or(|lease| {
            lease.refresh_loss();
            !lease.loss().is_lost()
        })
    }

    pub async fn close(self) -> io::Result<()> {
        let _ = self.stop.send(());
        self.session.shutdown().await;
        let stopped = self.presence.await;
        self.live.shutdown().await.map_err(runtime_error)?;
        stopped.map_err(io::Error::other)?.map_err(runtime_error)
    }
}

pub(super) struct Connecting {
    pub events: channel::Receiver<ConnectEvent>,
    cancelled: Arc<AtomicBool>,
    wake: Arc<Notify>,
    worker: thread::JoinHandle<io::Result<()>>,
    pin: Option<mpsc::SyncSender<PinInput>>,
}

pub(super) struct Context {
    pub executor: Arc<Runtime>,
    pub forget_queue: mercury_core::ForgetQueue,
    pub power: Arc<KindlePowerManager>,
    pub inbox: PathBuf,
}

impl Connecting {
    pub fn start(
        context: Context,
        scan: Scan,
        row: (Device, LinkSelection),
    ) -> Result<Self, (io::Error, Box<Scan>)> {
        let cancelled = scan.cancelled.clone();
        let worker_flag = cancelled.clone();
        let wake = Arc::new(Notify::new());
        let worker_wake = wake.clone();
        let (start, wait) = mpsc::sync_channel(1);
        let (pin, code) = mpsc::sync_channel(1);
        let (sender, events) = channel::channel(8);
        let worker = match thread::Builder::new()
            .name("mercury-handoff".into())
            .spawn(move || {
                let scan = wait.recv().map_err(io::Error::other)?;
                let result = connect(
                    &context,
                    scan,
                    row,
                    worker_flag,
                    worker_wake,
                    sender.clone(),
                    code,
                )
                .map(Box::new);
                match sender.blocking_send(ConnectEvent::Complete(result)) {
                    Err(channel::error::SendError(ConnectEvent::Complete(Ok(link)))) => {
                        context.executor.block_on(link.close())
                    }
                    Err(channel::error::SendError(ConnectEvent::Complete(Err(
                        HandoffError::Cleanup(error),
                    )))) => Err(runtime_error(error)),
                    _ => Ok(()),
                }
            }) {
            Ok(worker) => worker,
            Err(error) => return Err((error, Box::new(scan))),
        };
        if let Err(mpsc::SendError(scan)) = start.send(scan) {
            return Err((io::ErrorKind::BrokenPipe.into(), Box::new(scan)));
        }
        Ok(Self {
            events,
            cancelled,
            wake,
            worker,
            pin: Some(pin),
        })
    }

    pub fn code(&mut self, code: Pin) -> io::Result<()> {
        if self.is_cancelled() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let value = code.value();
        if value.len() != 6 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "enter six digits",
            ));
        }
        self.pin
            .take()
            .ok_or(io::ErrorKind::NotConnected)?
            .try_send(PinInput::Code(code))
            .map_err(|_| io::ErrorKind::NotConnected.into())
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.wake.notify_one();
        if let Some(pin) = &self.pin {
            let _ = pin.try_send(PinInput::Cancel);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub async fn close(self) -> io::Result<()> {
        self.cancel();
        drop(self.pin);
        let mut events = self.events;
        let mut closed = Ok(());
        events.close();
        while let Some(event) = events.recv().await {
            match event {
                ConnectEvent::Complete(Ok(link)) => closed = closed.and(link.close().await),
                ConnectEvent::Complete(Err(HandoffError::Cleanup(error))) => {
                    closed = closed.and(Err(runtime_error(error)));
                }
                _ => {}
            }
        }
        let joined = tokio::task::spawn_blocking(move || self.worker.join())
            .await
            .map_err(io::Error::other)
            .and_then(|worker| worker.map_err(|_| io::Error::other("handoff worker failed")))?;
        closed.and(joined)
    }
}

fn connect(
    context: &Context,
    mut scan: Scan,
    row: (Device, LinkSelection),
    cancelled: Arc<AtomicBool>,
    wake: Arc<Notify>,
    events: channel::Sender<ConnectEvent>,
    code: mpsc::Receiver<PinInput>,
) -> Result<Link, HandoffError> {
    let (row, link) = row;
    let deadline = Instant::now() + CONNECT_BUDGET;
    let _guard = match context.power.acquire_transfer(CONNECT_BUDGET) {
        Ok(guard) => guard,
        Err(error) => {
            context
                .executor
                .block_on(scan.sdk.stop_discovery())
                .map_err(HandoffError::Cleanup)?;
            return Err(Error::Io(error).into());
        }
    };
    let code = std::sync::Mutex::new(code);
    let flag = cancelled.clone();
    let expected = match row.authentication() {
        D1Authentication::Resume(peer) => Some(peer),
        D1Authentication::Pair => None,
        _ => return Err(Error::UntrustedPeer.into()),
    };
    let prompted = AtomicBool::new(false);
    scan.prompt
        .set(Box::new(move |role, until, stop| {
            if expected.is_some()
                || prompted.swap(true, Ordering::AcqRel)
                || flag.load(Ordering::Acquire)
                || stop()
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let until = until.min(Instant::now() + Duration::from_secs(60));
            if role == BleRole::Peripheral {
                let remaining = until.saturating_duration_since(Instant::now());
                let invitation = SpakeInvitation::generate(remaining).map_err(io::Error::other)?;
                let digits = Zeroizing::new(*invitation.code().map_err(io::Error::other)?);
                events
                    .blocking_send(ConnectEvent::DisplayPin(digits, until))
                    .map_err(|_| io::ErrorKind::BrokenPipe)?;
                Ok(invitation)
            } else {
                let receiver = code.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
                invite(&events, &receiver, until, &|| {
                    flag.load(Ordering::Acquire) || stop()
                })
            }
        }))
        .map_err(|_| Error::Cancelled)?;
    context.executor.block_on(async {
        let power_failed = async {
            let mut tick = tokio::time::interval(POWER_CHECK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let status = context.power.snapshot();
                if status.suspend_deferral_failed || status.cleanup_pending {
                    break;
                }
            }
        };
        let cancelled = async {
            if !cancelled.load(Ordering::Acquire) {
                wake.notified().await;
            }
        };
        let stopped = async {
            tokio::select! {
                biased;
                () = cancelled => Error::Cancelled,
                () = power_failed => Error::Cancelled,
                () = tokio::time::sleep_until(deadline.into()) => Error::Timeout,
            }
        };
        tokio::pin!(stopped);
        let result = tokio::select! {
            biased;
            error = &mut stopped => Err(error),
            result = scan.sdk.connect_via(row, link) => result,
        };
        if result.is_err() {
            scan.sdk
                .stop_discovery()
                .await
                .map_err(HandoffError::Cleanup)?;
        }
        let live = result?;
        if live.info().path != link.path {
            live.shutdown().await.map_err(HandoffError::Cleanup)?;
            return Err(Error::Protocol("active medium differs from selected path").into());
        }
        if expected.is_some_and(|peer| peer != live.info().peer_id) {
            live.shutdown().await.map_err(HandoffError::Cleanup)?;
            return Err(Error::UntrustedPeer.into());
        }
        let direct = matches!(live.info().path, PathKind::DirectWifi | PathKind::Hotspot);
        let config = Config {
            platform: "kindle".into(),
            network: "auto".into(),
            central: true,
            nonce: [0; 4],
            remote: None,
            inbox: context.inbox.clone(),
            kindle: true,
            disrupted: false,
        };
        let opening = tokio::select! {
            biased;
            error = &mut stopped => Err(error),
            session = Session::start_managed(live.peer().clone(), config, None, None, &context.forget_queue) => session.map_err(Error::Io),
        };
        match opening {
            Ok(None) => {
                live.shutdown().await.map_err(HandoffError::Cleanup)?;
                Err(HandoffError::Forgotten)
            }
            Ok(Some(session)) => {
                let display_platform = match session.remote() {
                    "android" => "Android",
                    "windows" => "Windows",
                    _ => {
                        session.shutdown().await;
                        live.shutdown().await.map_err(HandoffError::Cleanup)?;
                        return Err(Error::Protocol("invalid Mercury platform").into());
                    }
                };
                // connect consumes the discovery round. Keep trusted-only presence
                // running until shutdown, without accepting a second session.
                let (stop, mut done) = tokio::sync::oneshot::channel();
                let options = scan.options;
                let (ready, advertising) = watch::channel(false);
                let presence = tokio::spawn(async move {
                    let mut sdk = scan.sdk.with_foreground(false);
                    let run = async {
                        loop {
                            if let Ok(mut stream) = sdk.discover_with_options(options).await {
                                ready.send_replace(true);
                                while stream.next_event().await.is_ok() {}
                                ready.send_replace(false);
                            }
                            sdk.stop_discovery().await?;
                            tokio::time::sleep(Duration::from_millis(600)).await;
                        }
                    };
                    tokio::select! { _ = &mut done => (), result = run => return result }
                    sdk.stop_discovery().await
                });
                Ok(Link {
                    stop,
                    presence,
                    options,
                    advertising,
                    live,
                    session,
                    lan: if direct { None } else { scan.lan },
                    network: if direct { Network::P2p } else { Network::Lan },
                    display_platform,
                })
            }
            Err(e) => {
                live.shutdown().await.map_err(HandoffError::Cleanup)?;
                Err(e.into())
            }
        }
    })
}

fn invite(
    events: &channel::Sender<ConnectEvent>,
    code: &mpsc::Receiver<PinInput>,
    until: Instant,
    stopped: &dyn Fn() -> bool,
) -> io::Result<SpakeInvitation> {
    events
        .blocking_send(ConnectEvent::Pin(until))
        .map_err(|_| io::ErrorKind::BrokenPipe)?;
    while !stopped() {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match code.recv_timeout(remaining.min(SDK_PIN_CHECK)) {
            Ok(PinInput::Code(code)) if !stopped() && Instant::now() < until => {
                return SpakeInvitation::new(code.value(), Duration::from_secs(30))
                    .map_err(|_| io::ErrorKind::InvalidInput.into());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            _ => break,
        }
    }
    Err(if stopped() {
        io::ErrorKind::Interrupted
    } else {
        io::ErrorKind::TimedOut
    }
    .into())
}

pub(super) fn runtime_error(error: Error) -> io::Error {
    match error {
        Error::Io(error) => error,
        Error::Timeout => io::ErrorKind::TimedOut.into(),
        Error::UntrustedPeer | Error::Security(_) | Error::InvitationUnavailable => {
            io::ErrorKind::PermissionDenied.into()
        }
        Error::Disconnected => io::ErrorKind::NotConnected.into(),
        _ => io::Error::other("handoff protocol failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_cancel_wakes_pending_pin() {
        let (events, mut prompts) = channel::channel(1);
        let (pin, code) = mpsc::sync_channel(1);
        let stopped = AtomicBool::new(false);
        thread::scope(|scope| {
            let cancelled = &stopped;
            let worker = scope.spawn(move || {
                invite(
                    &events,
                    &code,
                    Instant::now() + Duration::from_secs(3),
                    &|| cancelled.load(Ordering::Acquire),
                )
                .map(|_| ())
                .unwrap_err()
                .kind()
            });
            assert!(matches!(
                prompts.blocking_recv(),
                Some(ConnectEvent::Pin(_))
            ));
            stopped.store(true, Ordering::Release);
            assert!(pin.try_send(PinInput::Cancel).is_ok());
            assert_eq!(worker.join().unwrap(), io::ErrorKind::Interrupted);
        });
    }
}
