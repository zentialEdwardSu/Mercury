use super::{super::worker::question, Shared, state::State};
use serde_json::json;
use std::io;
type Result<T> = io::Result<T>;
use peer_platform::{LocalInterfaceLease, PathKind, WifiRole, WirelessAttempt, WirelessPlan};
use peer_platform_windows::{
    LegacyStaOutcome, WindowsLocalInterface, WindowsPhysicalAdapter, WindowsPlatform,
    WindowsWireless, WindowsWlanState, WirelessPolicy, windows_ipv4_gateways,
    windows_local_interfaces, windows_physical_adapters, windows_ready_wlan_interfaces,
};
use peer_runtime::bootstrap::{P2pClientMode, WifiDirectOptions};
use std::{sync::Arc, time::Instant};

mod lan_watch;
mod radio;
pub(in crate::host) use lan_watch::direct_lost;
pub(super) use lan_watch::watch_lan;

pub struct SelectedLan {
    pub lease: Arc<dyn LocalInterfaceLease>,
    pub prefix: u8,
}

fn lan_interfaces() -> Result<impl Iterator<Item = WindowsLocalInterface>> {
    Ok(windows_local_interfaces()?.into_iter().filter(|i| {
        i.kind == PathKind::Lan && (1..=32).contains(&i.prefix_len()) && !i.address.is_link_local()
    }))
}

struct Policy {
    role: WifiRole,
    consent: bool,
}

impl WirelessPolicy for Policy {
    fn allow_uplink_change(&self, plan: &WirelessPlan) -> bool {
        plan.role == self.role && (self.role == WifiRole::P2pGo || self.consent)
    }
}

fn driver(
    platform: &WindowsPlatform,
    adapter: [u8; 16],
    role: WifiRole,
    consent: bool,
) -> Result<WindowsWireless> {
    let driver = platform.wireless(adapter, [role], Arc::new(Policy { role, consent }))?;
    Ok(if role == WifiRole::LegacySta {
        driver.with_legacy_sta_handoff(consent)
    } else {
        driver
    })
}

pub fn recover(
    platform: &WindowsPlatform,
    state: &State,
    adapter: [u8; 16],
    deadline: Instant,
) -> Result<&'static str> {
    let station = Station::new(platform, adapter, false)?;
    let attempt = WirelessAttempt::new(1, 1, deadline);
    let confirmed = station
        .driver
        .recover_legacy_sta_with_cancel(&attempt, || false)
        .is_ok();
    station.finish(platform, state, false, confirmed)
}

pub struct Station {
    driver: Arc<WindowsWireless>,
    consent: bool,
    pub(crate) adapter: [u8; 16],
}

impl Station {
    fn new(platform: &WindowsPlatform, adapter: [u8; 16], consent: bool) -> Result<Self> {
        let driver = driver(platform, adapter, WifiRole::LegacySta, consent)?;
        Ok(Self {
            driver: Arc::new(driver),
            consent,
            adapter,
        })
    }

    pub fn prepare(
        platform: &WindowsPlatform,
        ui: &Shared,
        adapter: &WindowsPhysicalAdapter,
        deadline: Instant,
    ) -> Result<Self> {
        let interfaces = windows_ready_wlan_interfaces()?;
        let state = interfaces
            .get(&adapter.guid)
            .ok_or_else(|| io::Error::other("无线适配器正在使用"))?;
        let associated = *state == WindowsWlanState::Connected;
        if associated
            && question(
                ui,
                json!({"kind":"confirm","message":"此操作将暂时断开当前 Wi-Fi，是否继续？"}),
                deadline,
                None,
                false,
            )? != "yes"
        {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // The SDK rechecks the actual association before joining. An idle
        // adapter never receives permission to interrupt a future uplink.
        Self::new(platform, adapter.guid, associated)
    }

    pub(crate) fn options(&self) -> WifiDirectOptions {
        let mut options = WifiDirectOptions::new(self.driver.clone());
        options.client_mode = Some(P2pClientMode::LegacySta {
            allow_uplink_change: self.consent,
        });
        options
    }
    pub fn disrupted(&self) -> bool {
        self.driver.legacy_sta_status().uplink_changed == Some(true)
    }

    pub fn finish(
        &self,
        platform: &WindowsPlatform,
        state: &State,
        established: bool,
        cleanup_ok: bool,
    ) -> Result<&'static str> {
        let adapter = self.adapter;
        let status = self.driver.legacy_sta_status();
        #[cfg(test)]
        eprintln!("WLAN cleanup={cleanup_ok} established={established} evidence={status:?}");
        let result = match status.cleanup_outcome(cleanup_ok, established) {
            LegacyStaOutcome::Restored => Ok("restored"),
            LegacyStaOutcome::PreviouslyDisconnected => Ok("previously_disconnected"),
            LegacyStaOutcome::JournalAbsent => Ok("journal_absent"),
            LegacyStaOutcome::UserOverride => Err(io::Error::other("系统已改用其他网络")),
            LegacyStaOutcome::Unconfirmed => {
                return Err(io::Error::other("请检查 Wi-Fi 是否已恢复"));
            }
        };
        state.pending_clear(platform, adapter)?;
        result
    }
}

/// Select an existing hardware LAN using Windows' route cost, or the first
/// reachable physical interface when no default gateway is configured.
pub fn automatic_lan() -> Option<SelectedLan> {
    let physical = windows_physical_adapters().ok()?;
    let eligible = |i: &WindowsLocalInterface| {
        i.kind == PathKind::Lan
            && !i.address.is_link_local()
            && (1..=32).contains(&i.prefix_len())
            && physical.iter().any(|a| a.index == i.index)
    };
    let gateways = windows_ipv4_gateways()
        .unwrap_or_default()
        .into_iter()
        .map(|g| g.interface);
    let other = lan_interfaces().ok()?.collect::<Vec<_>>();
    gateways
        .chain(other)
        .filter(eligible)
        .find_map(|interface| {
            let prefix = interface.prefix_len();
            interface
                .open()
                .ok()
                .map(|lease| SelectedLan { lease, prefix })
        })
}

// Without a LAN the SDK requires a default route even for BLE discovery.
// Only the role authorizer can supply an operational driver after selection.
pub fn discovery_only() -> WifiDirectOptions {
    use peer_platform::{WifiCapabilities, WirelessDriver, WirelessImpact, WirelessLease};
    struct DiscoveryOnly;
    impl WirelessDriver for DiscoveryOnly {
        fn capabilities(&self) -> WifiCapabilities {
            WifiCapabilities::default()
        }
        fn preflight(&self, _: &WirelessPlan) -> Result<WirelessImpact> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn prepare(&self, _: &WirelessAttempt, _: &WirelessPlan) -> Result<Arc<dyn WirelessLease>> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
    WifiDirectOptions::new(Arc::new(DiscoveryOnly))
}

pub(in crate::host) enum DirectAdapter {
    Ready(WindowsPhysicalAdapter),
    Off,
    Unavailable,
}

const WIFI_OFF: &str =
    "电脑的 Wi-Fi 已关闭，无法使用 Wi-Fi Direct。请在 Windows 设置中开启 Wi-Fi 后重试。";
const WIFI_UNAVAILABLE: &str = "电脑的无线网卡暂不可用，请检查 Wi-Fi 是否已开启后重试。";

impl DirectAdapter {
    pub fn for_handoff(&self) -> Result<&WindowsPhysicalAdapter> {
        match self {
            Self::Ready(device) => Ok(device),
            Self::Off => Err(io::Error::new(io::ErrorKind::NetworkDown, WIFI_OFF)),
            Self::Unavailable => Err(io::Error::new(
                io::ErrorKind::NotConnected,
                WIFI_UNAVAILABLE,
            )),
        }
    }

    pub fn connection_issue(&self, error: &peer_runtime::Error) -> Option<&'static str> {
        use peer_runtime::Error;
        // The switch can change while pairing or joining the group. Don't
        // reinterpret a refusal, a cancelled prompt or a bad pairing code.
        let network_failure = match error.root_cause() {
            Error::Io(e) => e.kind() != io::ErrorKind::Interrupted,
            Error::Timeout | Error::Disconnected => true,
            _ => false,
        };
        if !network_failure {
            return None;
        }
        match self {
            Self::Off => Some(WIFI_OFF),
            Self::Unavailable => Some(WIFI_UNAVAILABLE),
            Self::Ready(device) => radio::is_off(device.guid).then_some(WIFI_OFF),
        }
    }
}

pub fn automatic_adapter() -> DirectAdapter {
    let states = windows_ready_wlan_interfaces().unwrap_or_default();
    select_adapter(
        windows_physical_adapters().unwrap_or_default(),
        &states,
        radio::is_off,
    )
}

fn select_adapter(
    devices: Vec<WindowsPhysicalAdapter>,
    states: &std::collections::BTreeMap<[u8; 16], WindowsWlanState>,
    is_off: impl Fn([u8; 16]) -> bool,
) -> DirectAdapter {
    let mut fallback = DirectAdapter::Unavailable;
    let selected = devices
        .into_iter()
        .filter(|a| a.is_wifi)
        .filter(|device| {
            if is_off(device.guid) {
                fallback = DirectAdapter::Off;
                return false;
            }
            states.contains_key(&device.guid)
        })
        .min_by_key(|a| (states[&a.guid] == WindowsWlanState::Connected, a.index));
    selected.map_or(fallback, DirectAdapter::Ready)
}

pub fn automatic_go(
    platform: &WindowsPlatform,
    adapter: &WindowsPhysicalAdapter,
) -> Result<WifiDirectOptions> {
    Ok(WifiDirectOptions::new(Arc::new(driver(
        platform,
        adapter.guid,
        WifiRole::P2pGo,
        false,
    )?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use peer_runtime::Error;
    use std::collections::BTreeMap;

    fn wifi(id: u8) -> WindowsPhysicalAdapter {
        WindowsPhysicalAdapter {
            name: String::new(),
            index: id.into(),
            guid: [id; 16],
            is_wifi: true,
        }
    }

    #[test]
    fn wired_lan_does_not_hide_a_disabled_direct_adapter() {
        let ethernet = WindowsPhysicalAdapter {
            is_wifi: false,
            ..wifi(1)
        };
        // An off adapter can also disappear from the SDK's ready list.
        for states in [
            BTreeMap::new(),
            BTreeMap::from([([2; 16], WindowsWlanState::Disconnected)]),
        ] {
            let adapter =
                select_adapter(vec![ethernet.clone(), wifi(2)], &states, |id| id == [2; 16]);
            let error = Error::Io(adapter.for_handoff().unwrap_err());
            assert_eq!(adapter.connection_issue(&error), Some(WIFI_OFF));
            assert_eq!(adapter.connection_issue(&Error::Cancelled), None);
            assert_eq!(
                adapter.connection_issue(&Error::Rejected {
                    code: 1,
                    message: String::new()
                }),
                None
            );
        }
    }

    #[test]
    fn prefers_idle_wifi_but_never_prefers_an_off_adapter() {
        let states = BTreeMap::from([
            ([1; 16], WindowsWlanState::Disconnected),
            ([2; 16], WindowsWlanState::Connected),
        ]);
        for (off, expected) in [(false, 1), (true, 2)] {
            let adapter =
                select_adapter(vec![wifi(1), wifi(2)], &states, |id| off && id == [1; 16]);
            assert_eq!(adapter.for_handoff().unwrap().index, expected);
        }
        let missing = select_adapter(vec![wifi(3)], &states, |_| false);
        assert_eq!(
            missing.connection_issue(&Error::Disconnected),
            Some(WIFI_UNAVAILABLE)
        );
    }
}
