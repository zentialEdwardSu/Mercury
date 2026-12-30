use super::{
    Result, Shared, err, network, state,
    worker::{self, Inbox, Round, question},
};
use peer_platform::{BleDriver, bluetooth::RfcommProvider};
use peer_platform_windows::{WindowsPlatform, WindowsRfcomm};
use peer_runtime::{
    BluetoothPairingMode, DirectRole, DiscoverySources, Error, PeerRuntime, PeerSdk,
    bootstrap::WifiDirectOptions,
};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

fn discovery<B: BleDriver + 'static>(
    round: &mut Round<'_>,
    lan: Option<&network::SelectedLan>,
    direct: Option<WifiDirectOptions>,
    rfcomm: Option<Arc<dyn RfcommProvider>>,
    open: impl Fn() -> std::io::Result<Arc<B>> + Send + Sync + 'static,
    authorize: impl Fn(DirectRole, std::time::Instant) -> std::result::Result<WifiDirectOptions, Error>
    + Send
    + Sync
    + 'static,
) -> Result<(PeerSdk, DiscoverySources)> {
    // Keep the factory on the SDK so it can reopen BLE after a radio transition.
    let (mut sdk, sources) = round.sdk(
        lan.map(|l| (l.lease.clone(), l.prefix)),
        direct,
        Some(open),
        rfcomm,
    )?;
    if sources.ble {
        sdk = sdk.with_wifi_direct_role_authorizer(move |_, role, until| {
            std::future::ready(authorize(role, until))
        });
    }
    Ok((sdk, sources))
}

pub(in crate::host) struct Transport {
    state: Arc<state::State>,
    platform: Arc<WindowsPlatform>,
}
pub(super) fn run(ui: Shared, runtime: PeerRuntime, state: Arc<state::State>) {
    let platform = match state::dll_path().and_then(WindowsPlatform::load_for_ble_handoff) {
        Ok(p) => Arc::new(p),
        Err(_) => {
            let mut m = ui.lock().unwrap();
            m.error = Some("sdk_unavailable".into());
            m.notify_view();
            return;
        }
    };
    worker::run(ui, runtime, Transport { platform, state })
}
impl Transport {
    pub(in crate::host) async fn round(&self, round: &mut Round<'_>) -> Result<()> {
        let platform = &self.platform;
        let state = &self.state;
        let ui = round.ui;
        #[cfg(test)]
        let allow_lan = std::env::var_os("MERCURY_TEST_NO_LAN").is_none();
        #[cfg(not(test))]
        let allow_lan = true;
        let lan = allow_lan.then(network::automatic_lan).flatten();
        let bt = WindowsRfcomm::default().with_pairing_mode(BluetoothPairingMode::Application);
        let rfcomm: Option<Arc<dyn RfcommProvider>> = bt
            .radio_address()
            .ok()
            .map(|_| Arc::new(bt) as Arc<dyn RfcommProvider>);
        let radio = platform.clone();
        let station = Arc::new(Mutex::new(None));
        let paths = round.paths.clone();
        let direct = if lan.is_some() {
            None
        } else {
            let ready = matches!(
                paths.direct_adapter.get_or_init(network::automatic_adapter),
                network::DirectAdapter::Ready(_)
            );
            (ready || rfcomm.is_none()).then(network::discovery_only)
        };
        let (p, s, u, slot) = (platform.clone(), state.clone(), ui.clone(), station.clone());
        let (sdk, sources) = discovery(
            round,
            lan.as_ref(),
            direct,
            rfcomm,
            move || radio.ble(),
            move |role, until| {
                // The physical-device test can observe both discovery media
                // without ever authorizing a Wi-Fi Direct handoff.
                #[cfg(test)]
                if std::env::var_os("MERCURY_PROBE_KEEP_WIFI").is_some() {
                    return Err(Error::Cancelled);
                }
                {
                    let mut model = u.lock().unwrap();
                    if !model.allow_direct() {
                        return Err(Error::Cancelled);
                    }
                    model.journal.note(crate::host::Code::Handoff);
                    model.set_stage("preparing_direct");
                }
                let a = paths
                    .direct_adapter
                    .get_or_init(network::automatic_adapter)
                    .for_handoff()?;
                if let Some(previous) = s.pending(&*p)? {
                    if question(
                        &u,
                        json!({"kind":"confirm","message":"restore_wifi"}),
                        until,
                        None,
                        false,
                    )? != "yes"
                    {
                        return Err(Error::Cancelled);
                    }
                    network::recover(&p, &s, previous, until)?;
                }
                if role == DirectRole::GroupOwner {
                    return network::automatic_go(&p, a)
                        .map(|o| paths.track(o, &u))
                        .map_err(Error::Io);
                }
                network::recover(&p, &s, a.guid, until)?;
                let prepared = network::Station::prepare(&p, &u, a, until)?;
                let mut current = slot.lock().unwrap();
                if current.is_some() || u.lock().unwrap().cancel {
                    return Err(Error::Cancelled);
                }
                s.pending_begin(&*p, prepared.adapter)?;
                let opts = paths.track(prepared.options(), &u);
                *current = Some(prepared);
                Ok(opts)
            },
        )?;
        let (stop_monitor, stopped) = oneshot::channel();
        let monitor = allow_lan.then(|| {
            tokio::spawn(network::watch_lan(
                lan.as_ref().map(|lan| lan.lease.clone()),
                ui.clone(),
                stopped,
            ))
        });
        let result = round
            .serve(sdk, sources, || {
                Ok(Inbox {
                    staging: state.inbox().map_err(err)?,
                    disrupted: station
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(network::Station::disrupted),
                    destination: None,
                })
            })
            .await;
        let station = station.lock().unwrap().take();
        let platform = platform.clone();
        let state = state.clone();
        let ui = ui.clone();
        let established = round.established;
        let executor = tokio::runtime::Handle::current();
        // Discovery owns only the picker. Keep the LAN loss subscription
        // with the selected route until link shutdown finishes.
        let monitor = if round.handoff.is_some() {
            Some((stop_monitor, monitor))
        } else {
            drop(stop_monitor);
            if let Some(monitor) = monitor {
                let _ = monitor.await;
            }
            None
        };
        round.hand_off(move |ok| {
            if let Some((stop, task)) = monitor {
                drop(stop);
                if let Some(task) = task {
                    let _ = executor.block_on(task);
                }
            }
            let station_cleanup = station.map_or(Ok(()), |station| {
                let outcome = station.finish(&platform, &state, established, ok);
                if matches!(outcome, Ok("restored")) {
                    ui.lock().unwrap().journal.note(crate::host::Code::Restored);
                }
                outcome.map(|_| ()).map_err(err)
            });
            let lan_cleanup = lan.map_or(Ok(()), |l| l.lease.close().map_err(err));
            station_cleanup.and(lan_cleanup)
        });
        result
    }
}

#[cfg(test)]
#[path = "ble_tests.rs"]
mod ble_tests;
