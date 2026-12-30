//! Bind OS notifications to the actual data route, never to the default uplink.
use super::Round;
#[cfg(windows)]
use crate::host::desktop::DirectAdapter;
use crate::host::{Code, Metrics, Shared};
use peer_platform::{
    LeaseLoss, PathKind, WifiCapabilities, WifiRole, WirelessAttempt, WirelessDriver,
    WirelessImpact, WirelessLease, WirelessPlan,
};
use peer_runtime::{Connection, bootstrap::WifiDirectOptions};
use std::{
    io,
    net::IpAddr,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub(in crate::host) struct Paths {
    pub(super) lan: Option<LeaseLoss>,
    #[cfg(windows)]
    pub(in crate::host) direct_adapter: Arc<std::sync::OnceLock<DirectAdapter>>,
    direct: Arc<Mutex<Option<Direct>>>,
}

#[derive(Clone)]
pub(in crate::host) struct Direct {
    id: Option<u64>,
    pub index: u32,
    pub address: IpAddr,
    loss: LeaseLoss,
}

struct Tracked {
    inner: Arc<dyn WirelessDriver>,
    paths: Paths,
    ui: Shared,
}

impl WirelessDriver for Tracked {
    fn capabilities(&self) -> WifiCapabilities {
        self.inner.capabilities()
    }

    fn preflight(&self, plan: &WirelessPlan) -> io::Result<WirelessImpact> {
        let mut m = self.ui.lock().unwrap();
        m.journal.note(match plan.role {
            WifiRole::P2pGo | WifiRole::SoftAp => Code::DirectOwner,
            WifiRole::P2pClient | WifiRole::LegacySta => Code::DirectClient,
        });
        drop(m);
        self.inner.preflight(plan).inspect_err(|e| {
            self.ui.lock().unwrap().journal.capture(
                Code::DirectCheckFailed,
                "WirelessDriver::preflight",
                e,
            );
        })
    }

    fn preflight_attempt(
        &self,
        attempt: &WirelessAttempt,
        plan: &WirelessPlan,
    ) -> io::Result<WirelessImpact> {
        let mut m = self.ui.lock().unwrap();
        m.journal.note(match plan.role {
            WifiRole::P2pGo | WifiRole::SoftAp => Code::DirectOwner,
            WifiRole::P2pClient | WifiRole::LegacySta => Code::DirectClient,
        });
        drop(m);
        self.inner
            .preflight_attempt(attempt, plan)
            .inspect_err(|e| {
                self.ui.lock().unwrap().journal.capture(
                    Code::DirectCheckFailed,
                    "WirelessDriver::preflight_attempt",
                    e,
                );
            })
    }

    fn prepare(
        &self,
        attempt: &WirelessAttempt,
        plan: &WirelessPlan,
    ) -> io::Result<Arc<dyn WirelessLease>> {
        let operation = {
            let mut m = self.ui.lock().unwrap();
            if !m.allow_direct() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            m.journal.note(Code::DirectPreparing);
            m.operation_id.clone()
        };
        let result = self.inner.prepare(attempt, plan);
        {
            let mut m = self.ui.lock().unwrap();
            if operation == m.operation_id && m.can_cancel() {
                match &result {
                    Ok(_) => m.journal.note(Code::DirectPrepared),
                    Err(e) => {
                        m.journal
                            .capture(Code::DirectSetupFailed, "WirelessDriver::prepare", e)
                    }
                }
            }
        }
        let lease = result?;
        // Do not extend the lease lifetime. The SDK owns radio restoration.
        *self.paths.direct.lock().unwrap() = Some(Direct {
            id: lease.lease_id(),
            index: lease.interface_index(),
            address: lease.local_addr(),
            loss: lease.loss().clone(),
        });
        Ok(lease)
    }
}

impl Paths {
    pub(in crate::host) fn track(
        &self,
        mut opts: WifiDirectOptions,
        ui: &Shared,
    ) -> WifiDirectOptions {
        opts.driver = Arc::new(Tracked {
            inner: opts.driver,
            paths: self.clone(),
            ui: ui.clone(),
        });
        opts
    }

    fn selected(&self, path: PathKind, id: Option<u64>) -> Option<(LeaseLoss, Option<Direct>)> {
        match path {
            PathKind::Lan => Some((self.lan.clone()?, None)),
            PathKind::DirectWifi => {
                let direct = self.direct.lock().unwrap().clone()?;
                (direct.id == id).then(|| (direct.loss.clone(), Some(direct)))
            }
            _ => None,
        }
    }
}

impl Round<'_> {
    pub(super) fn watch_route(&self, link: &Connection, tasks: &mut tokio::task::JoinSet<()>) {
        let peer = link.peer().clone();
        let route = peer.control_route();
        let Some((loss, direct)) = self
            .paths
            .selected(link.info().path, route.identity.lease_id)
        else {
            return;
        };
        #[cfg(target_os = "android")]
        let app = self.app.clone();
        let ui = self.ui.clone();
        tasks.spawn(async move {
            let mut lost = loss.subscribe();
            let event = async {
                let Some(direct) = direct else {
                    return std::future::pending::<()>().await;
                };
                #[cfg(windows)]
                crate::host::desktop::direct_lost(direct).await;
                #[cfg(target_os = "android")]
                crate::host::android::direct_lost(app, direct).await;
            };
            let code = tokio::select! {
                result = lost.wait_for(|v| *v) => {
                    if result.is_err() { return; }
                    #[cfg(test)]
                    eprintln!("route loss=lease");
                    Code::LeaseLost
                }
                () = event => {
                    #[cfg(test)]
                    eprintln!("route loss=interface");
                    if cfg!(windows) {Code::InterfaceLost} else {Code::GroupLost}
                }
            };
            // A route can be replaced in the same SDK session. Never close
            // a promoted path or interrupt a mobile session that has fallback
            // routes to recover on.
            if peer.control_route() == route {
                let mut m = ui.lock().unwrap();
                if m.busy && !m.closing {
                    let metrics = m.active.as_ref().map(Metrics::active).unwrap_or_default();
                    m.journal.record(code, metrics);
                }
                drop(m);
                let has_mobile_recovery = peer
                    .subscribe_candidates()
                    .is_some_and(|rx| rx.borrow().iter().any(|c| c.path != peer.path_kind()));
                if !has_mobile_recovery {
                    peer.request_close();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_handoff_ignores_old_lan_and_replaced_lease() {
        let lan = LeaseLoss::default();
        let direct = LeaseLoss::default();
        let paths = Paths {
            lan: Some(lan.clone()),
            direct: Arc::new(Mutex::new(Some(Direct {
                id: Some(42),
                index: 10,
                address: "192.0.2.2".parse().unwrap(),
                loss: direct.clone(),
            }))),
            ..Default::default()
        };
        lan.mark_lost();
        assert!(paths.selected(PathKind::DirectWifi, Some(41)).is_none());
        let (loss, binding) = paths.selected(PathKind::DirectWifi, Some(42)).unwrap();
        assert_eq!(binding.unwrap().index, 10);
        assert!(!*loss.subscribe().borrow());
        assert!(
            *paths
                .selected(PathKind::Lan, None)
                .unwrap()
                .0
                .subscribe()
                .borrow()
        );
        direct.mark_lost();
        assert!(*loss.subscribe().borrow());
        assert!(Paths::default().selected(PathKind::Lan, None).is_none());
    }
}
