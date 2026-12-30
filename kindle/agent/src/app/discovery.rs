//! Keep one foreground SDK picker. A row can gain or lose paths without
//! changing its UI handle. Only authenticated sessions can authorize files.
use super::connection::runtime_error;
#[cfg(test)]
#[path = "discovery_tests.rs"]
mod tests;
use peer_platform::{BleDriver, BleRole, D1Authentication};
use peer_platform_kindle::{KindleGroupDriver, KindleWlanAddress, SupervisedKindleGroupDriver};
use peer_runtime::{
    Device, Discovery, DiscoveryEvent, DiscoveryOptions, LinkSelection, LocalInterfaceLease,
    PathKind, PeerRuntime, PeerSdk,
    bootstrap::{ConnectionRoute, SpakeInvitation, WifiDirectOptions},
};
use std::{
    io,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

type Prompt =
    Box<dyn Fn(BleRole, Instant, &dyn Fn() -> bool) -> io::Result<SpakeInvitation> + Send + Sync>;
pub(super) struct Scan {
    pub sdk: PeerSdk,
    pub options: DiscoveryOptions,
    pub events: Discovery,
    pub rows: Vec<Device>,
    pub lan: Option<Arc<dyn LocalInterfaceLease>>,
    pub address: Option<KindleWlanAddress>,
    pub ble_ended: Arc<AtomicBool>,
    pub cancelled: Arc<AtomicBool>,
    pub prompt: Arc<OnceLock<Prompt>>,
}
fn sources(mut requested: DiscoveryOptions, has_lan: bool) -> io::Result<DiscoveryOptions> {
    requested.udp &= has_lan;
    if !requested.udp && !requested.ble {
        return Err(io::ErrorKind::NotConnected.into());
    }
    Ok(requested)
}

impl Scan {
    pub async fn start(
        options: DiscoveryOptions,
        ble: Arc<dyn BleDriver>,
        runtime: PeerRuntime,
        name: &str,
        foreground: bool,
    ) -> io::Result<Self> {
        // Binding UDP can fail even after a successful address lookup (DHCP
        // renewal, suspend, or interface removal). BLE owns neither resource.
        let binding = tokio::task::spawn_blocking(|| {
            let address = KindleWlanAddress::current().ok()?;
            Some((address, address.lease().ok()?))
        })
        .await
        .map_err(io::Error::other)?;
        Self::open(options, ble, runtime, name, foreground, binding).await
    }

    async fn open(
        requested: DiscoveryOptions,
        ble: Arc<dyn BleDriver>,
        runtime: PeerRuntime,
        name: &str,
        foreground: bool,
        binding: Option<(KindleWlanAddress, Arc<dyn LocalInterfaceLease>)>,
    ) -> io::Result<Self> {
        let options = sources(requested, binding.is_some())?;
        let ble_ended = Arc::new(AtomicBool::new(false));
        let ble: Arc<dyn BleDriver> = if options.udp {
            ble
        } else {
            Arc::new(super::ble_round::BleRound::new(ble, ble_ended.clone()))
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let (address, lan) = binding.unzip();
        let route = match (address, &lan) {
            (Some(addr), Some(interface)) => ConnectionRoute::Lan {
                interface: interface.clone(),
                prefix: addr.prefix,
            },
            _ => ConnectionRoute::WifiDirect(WifiDirectOptions::new(Arc::new(
                KindleGroupDriver::standalone(),
            ))),
        };
        let flag = cancelled.clone();
        // Probe the AP and its channel only for a selected Direct path. A
        // missing association must never prevent scanning or LAN discovery.
        let sdk = PeerSdk::new(runtime, ble, route).with_wifi_direct_authorizer(move |_, _, _| {
            let flag = flag.clone();
            async move {
                let Some(original) = address else {
                    // The group supervisor must confirm the absence of an AP.
                    // A missing IPv4 binding alone is never proof of this.
                    return Ok(WifiDirectOptions::new(Arc::new(
                        KindleGroupDriver::standalone(),
                    )));
                };
                let driver = tokio::task::spawn_blocking(move || {
                    SupervisedKindleGroupDriver::new(original, move || flag.load(Ordering::Acquire))
                })
                .await
                .map_err(io::Error::other)??;
                Ok(WifiDirectOptions::new(Arc::new(driver)))
            }
        });
        let prompt: Arc<OnceLock<Prompt>> = Arc::default();
        let hook = prompt.clone();
        let mut sdk = sdk
            .with_device_name(name)
            .map_err(runtime_error)?
            .with_foreground(foreground)
            .with_pairing(move |role, deadline, stop| {
                hook.get().ok_or(io::ErrorKind::PermissionDenied)?(role, deadline, stop)
            });
        let events = sdk
            .discover_with_options(options)
            .await
            .map_err(runtime_error)?;
        Ok(Self {
            sdk,
            options,
            events,
            rows: Vec::new(),
            lan,
            address,
            ble_ended,
            cancelled,
            prompt,
        })
    }

    pub fn renew_after(&self, error: &peer_runtime::Error) -> bool {
        matches!(error, peer_runtime::Error::Timeout)
            || matches!(error, peer_runtime::Error::Io(e) if e.kind() == io::ErrorKind::Other)
                && self.ble_ended.swap(false, Ordering::AcqRel)
    }

    pub fn route_changed(&self) -> bool {
        let address = match KindleWlanAddress::current() {
            Ok(address) => Some(address),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotConnected | io::ErrorKind::AddrNotAvailable
                ) =>
            {
                None
            }
            Err(_) => return false,
        };
        address != self.address
            || self
                .lan
                .as_ref()
                .is_some_and(|lease| lease.loss().is_lost())
    }

    pub fn apply(&mut self, event: DiscoveryEvent) -> Option<(u64, Option<Device>)> {
        match event {
            DiscoveryEvent::Upsert(dev) => {
                if let Some(old) = self.rows.iter_mut().find(|d| d.id() == dev.id()) {
                    let previous = std::mem::replace(old, dev);
                    if previous.authentication() == dev.authentication()
                        && previous.incoming() == dev.incoming()
                        && previous.has_lan() == dev.has_lan()
                        && previous.has_ble() == dev.has_ble()
                        && previous.is_wifi_direct() == dev.is_wifi_direct()
                        && previous.links() == dev.links()
                        && previous.incoming_links() == dev.incoming_links()
                        && previous.short_code() == dev.short_code()
                        && previous.possible_peer() == dev.possible_peer()
                        && previous.display_name() == dev.display_name()
                    {
                        return None;
                    }
                } else if self.rows.len() < 32 {
                    self.rows.push(dev);
                } else {
                    return None;
                }
                Some((dev.id().1, Some(dev)))
            }
            DiscoveryEvent::Removed(key) | DiscoveryEvent::Merged { from: key, .. } => {
                let index = self.rows.iter().position(|d| d.id() == key)?;
                self.rows.remove(index);
                Some((key.1, None))
            }
        }
    }
    pub fn select_link(&self, d: Device) -> Option<LinkSelection> {
        let links = if d.incoming() {
            d.incoming_links()
        } else {
            d.links()
        };
        if self.lan.is_some() && links.iter().any(|l| l.path == PathKind::Lan) {
            return Some(LinkSelection::new(PathKind::Lan));
        }
        if links.iter().any(|l| l.path == PathKind::DirectWifi) {
            return Some(LinkSelection::new(PathKind::DirectWifi));
        }
        None
    }
    pub fn select(&self, id: u64) -> io::Result<(Device, LinkSelection)> {
        let device = self
            .rows
            .iter()
            .copied()
            .find(|d| d.id().1 == id && self.enabled(*d))
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let link = self
            .select_link(device)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        Ok((device, link))
    }
    pub fn enabled(&self, d: Device) -> bool {
        self.select_link(d).is_some()
            && matches!(
                d.authentication(),
                D1Authentication::Pair | D1Authentication::Resume(_)
            )
    }
    pub async fn close(mut self) -> io::Result<()> {
        self.cancelled.store(true, Ordering::Release);
        self.sdk.stop_discovery().await.map_err(runtime_error)
    }
}
