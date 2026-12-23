use super::{
    Result, Shared, err, network, state,
    worker::{self, Inbox, Round, question},
};
use peer_platform_windows::WindowsPlatform;
use peer_runtime::{DirectRole, Error, PeerRuntime};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

pub(in crate::host) struct Transport {
    state: Arc<state::State>,
    platform: Arc<WindowsPlatform>,
}
pub(super) fn run(ui: Shared, runtime: PeerRuntime, state: Arc<state::State>) {
    let platform = match state::dll_path().and_then(WindowsPlatform::load_for_ble_handoff) {
        Ok(p) => Arc::new(p),
        Err(_) => {
            ui.lock().unwrap().error = Some("未加载设备连接组件".into());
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
        let lan = std::env::var_os("MERCURY_TEST_NO_LAN")
            .is_none()
            .then(network::automatic_lan)
            .flatten();
        #[cfg(not(test))]
        let lan = network::automatic_lan();
        let direct =
            network::automatic_adapter().and_then(|a| network::automatic_go(platform, &a).ok());
        let ble = platform.ble().ok();
        let (mut sdk, options) = round.sdk(
            lan.as_ref().map(|l| (l.lease.clone(), l.prefix)),
            direct.clone(),
            ble,
        )?;
        let mut monitor = tokio::task::JoinSet::new();
        if let Some(l) = &lan {
            let lease = l.lease.clone();
            monitor.spawn(async move {
                while !lease.is_lost() {
                    let l = lease.clone();
                    if tokio::task::spawn_blocking(move || l.refresh_loss())
                        .await
                        .is_err()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            });
        }
        let station = Arc::new(Mutex::new(None));
        if direct.is_some() && options.ble {
            let (p, s, u, slot) = (platform.clone(), state.clone(), ui.clone(), station.clone());
            sdk = sdk.with_wifi_direct_role_authorizer(move |_, role, until| {
                let (p, s, u, slot) = (p.clone(), s.clone(), u.clone(), slot.clone());
                async move {
                    u.lock().unwrap().stage = "正在准备直连";
                    let a = network::automatic_adapter().ok_or(Error::Disconnected)?;
                    if let Some(previous) = s.pending(&*p)? {
                        if question(
                            &u,
                            json!({"kind":"confirm","message":"恢复上次中断的无线连接？"}),
                            until,
                            &|| false,
                        )? != "yes"
                        {
                            return Err(Error::Cancelled);
                        }
                        network::recover(&p, &s, previous, until)?;
                    }
                    if role == DirectRole::GroupOwner {
                        return network::automatic_go(&p, &a).map_err(Error::Io);
                    }
                    network::recover(&p, &s, a.guid, until)?;
                    let prepared = network::Station::prepare(&p, &u, &a, until)?;
                    let mut current = slot.lock().unwrap();
                    if current.is_some() || u.lock().unwrap().cancel {
                        return Err(Error::Cancelled);
                    }
                    s.pending_begin(&*p, prepared.adapter)?;
                    let opts = prepared.options();
                    *current = Some(prepared);
                    Ok(opts)
                }
            });
        }
        let result = round
            .serve(sdk, options, || {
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
        if let Some(station) = station.lock().unwrap().take() {
            station
                .finish(platform, state, round.established, round.cleanup_ok)
                .map_err(err)?;
        }
        drop(monitor);
        if let Some(l) = lan {
            l.lease.close().map_err(err)?;
        }
        result
    }
}
