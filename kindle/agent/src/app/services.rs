//! Mercury's own standby discovery and share watcher. Never toggle system radios.
use super::{App, store};
use crate::ipc::Service;
use peer_runtime::DiscoveryOptions;
use serde_json::json;
use std::io;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Services {
    pub wifi: bool,
    pub bluetooth: bool,
    pub export: bool,
}

impl Services {
    pub fn discovery(self, foreground: bool, paired: bool) -> Option<DiscoveryOptions> {
        if foreground {
            Some(DiscoveryOptions::default())
        } else if paired && (self.wifi || self.bluetooth) {
            Some(DiscoveryOptions {
                udp: self.wifi,
                ble: self.bluetooth,
            })
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Status {
    prefs: Services,
    wifi: bool,
    bluetooth: bool,
    exporting: bool,
}

impl App {
    pub(super) async fn publish_services(&mut self) -> io::Result<()> {
        if !self.ipc.ready {
            self.last_services = None;
            return Ok(());
        }
        let discovery = self.radio.scan().map(|s| s.options).or_else(|| {
            self.radio
                .connected()
                .map(|connected| &connected.link)
                .filter(|link| *link.advertising.borrow())
                .map(|link| link.options)
        });
        let status = Status {
            prefs: self.services,
            wifi: discovery.is_some_and(|options| options.udp),
            bluetooth: discovery.is_some_and(|options| options.ble),
            exporting: self.tasks.worker.is_some(),
        };
        if self.last_services == Some(status) {
            return Ok(());
        }
        self.event(
            "services",
            json!({
                "wifi": self.services.wifi, "bluetooth": self.services.bluetooth,
                "export": self.services.export, "wifi_active": status.wifi,
                "bluetooth_active": status.bluetooth, "exporting": status.exporting
            }),
        )
        .await?;
        self.last_services = Some(status);
        Ok(())
    }

    pub(super) async fn set_service(&mut self, service: Service, enabled: bool) -> io::Result<()> {
        // Re-emit the authoritative value even on a failed write.
        self.last_services = None;
        let (key, value) = match service {
            Service::Wifi => ("standby_wifi", &mut self.services.wifi),
            Service::Bluetooth => ("standby_bluetooth", &mut self.services.bluetooth),
            Service::Export => ("export", &mut self.services.export),
        };
        if *value != enabled {
            store::set_preference(key, enabled)?;
            *value = enabled;
        }
        if matches!(service, Service::Export) {
            if !enabled {
                self.stop_export().await?;
            }
            self.configure_overlay(None).await?;
            if enabled {
                self.handoff().await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standby_is_independent_of_foreground_and_requires_trust() {
        for wifi in [true, false] {
            for bluetooth in [true, false] {
                let p = Services {
                    wifi,
                    bluetooth,
                    export: false,
                };
                for paired in [true, false] {
                    let fg = p.discovery(true, paired).unwrap();
                    assert!(fg.udp && fg.ble);
                    let bg = p.discovery(false, paired);
                    assert_eq!(bg.is_some(), paired && (wifi || bluetooth));
                    if let Some(opts) = bg {
                        assert_eq!((opts.udp, opts.ble), (wifi, bluetooth));
                    }
                }
            }
        }
    }
    #[test]
    fn strict_service_command() {
        for name in ["wifi", "bluetooth", "export", "other"] {
            let object = json!({"op":"services","service":name,"enabled":false});
            assert_eq!(
                serde_json::from_value::<crate::ipc::Op>(object).is_ok(),
                name != "other"
            );
        }
    }
}
