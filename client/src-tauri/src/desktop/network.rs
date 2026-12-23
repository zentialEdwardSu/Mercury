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
                &|| false,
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
/// Prefer an idle hardware Wi-Fi adapter, avoiding a WLAN interruption when possible.
pub fn automatic_adapter() -> Option<WindowsPhysicalAdapter> {
    let states = windows_ready_wlan_interfaces().ok()?;
    let mut devices: Vec<_> = windows_physical_adapters()
        .ok()?
        .into_iter()
        .filter(|adapter| adapter.is_wifi && states.contains_key(&adapter.guid))
        .collect();
    devices.sort_by_key(|adapter| {
        (
            states[&adapter.guid] == WindowsWlanState::Connected,
            adapter.index,
        )
    });
    devices.into_iter().next()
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
