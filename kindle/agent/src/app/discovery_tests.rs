use super::*;
use peer_platform::{BleCandidate, BleEvent, BleGeneration, BleLinkId, CandidateId, D1Hint};
use std::{
    os::unix::fs::PermissionsExt,
    sync::{Mutex, mpsc},
    time::Duration,
};
use tokio::time::timeout;

#[test]
fn lost_station_does_not_enable_disabled_standby_sources() {
    for ble in [true, false] {
        for udp in [true, false] {
            for bound in [true, false] {
                let result = sources(DiscoveryOptions { ble, udp }, bound);
                if ble || (udp && bound) {
                    assert_eq!(
                        result.unwrap(),
                        DiscoveryOptions {
                            ble,
                            udp: udp && bound
                        }
                    );
                } else {
                    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotConnected);
                }
            }
        }
    }
}

// Only the adapter is simulated. The SDK, round lifetime, devices, and row
// projection use production code. Never access the device's real identity.
struct Scanner {
    tx: mpsc::Sender<BleEvent>,
    rx: Mutex<mpsc::Receiver<BleEvent>>,
    generation: Mutex<Option<BleGeneration>>,
    stopped: AtomicBool,
}
impl BleDriver for Scanner {
    fn roles(&self) -> Vec<BleRole> {
        vec![BleRole::Central]
    }
    fn supports_confirmed_stop(&self) -> bool {
        true
    }
    fn start_discovery_scan(&self, generation: BleGeneration) -> io::Result<()> {
        *self.generation.lock().unwrap() = Some(generation);
        for (id, direct) in [(1, false), (2, true)] {
            self.tx
                .send(BleEvent::CandidateFound {
                    generation,
                    candidate: BleCandidate {
                        id: CandidateId(id),
                        service_data: Some(vec![
                            0xd2,
                            D1Hint::connectable_flags(false, direct),
                            id as u8,
                            2,
                            3,
                            4,
                            5,
                            6,
                            7,
                            8,
                        ]),
                        manufacturer_data: Some(format!("fixture-{id}").into_bytes()),
                        connectable: Some(true),
                        rssi: Some(-42),
                    },
                })
                .unwrap();
        }
        Ok(())
    }
    fn next_event(&self, wait: Duration) -> io::Result<Option<BleEvent>> {
        Ok(self.rx.lock().unwrap().recv_timeout(wait).ok())
    }
    fn stop(&self, _: BleGeneration) -> io::Result<()> {
        self.stopped.store(true, Ordering::Release);
        Ok(())
    }
    fn start_scan(&self, _: BleGeneration) -> io::Result<()> {
        unreachable!()
    }
    fn start_advertising(&self, _: BleGeneration, _: Option<&[u8]>) -> io::Result<()> {
        unreachable!()
    }
    fn connect(&self, _: BleGeneration, _: CandidateId) -> io::Result<()> {
        unreachable!()
    }
    fn send(&self, _: BleGeneration, _: BleLinkId, _: &[u8]) -> io::Result<()> {
        unreachable!()
    }
    fn disconnect(&self, _: BleGeneration, _: BleLinkId) -> io::Result<()> {
        unreachable!()
    }
}

fn fixture() -> (tempfile::TempDir, PeerRuntime, Arc<Scanner>) {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let runtime = PeerRuntime::open_compact(root.path()).unwrap();
    let (tx, rx) = mpsc::channel();
    let ble = Arc::new(Scanner {
        tx,
        rx: Mutex::new(rx),
        generation: Mutex::default(),
        stopped: AtomicBool::new(false),
    });
    (root, runtime, ble)
}

#[tokio::test]
async fn picker_starts_on_the_current_host_even_without_wlan0() {
    let (_dir, runtime, ble) = fixture();
    let mut scan = Scan::start(DiscoveryOptions::default(), ble, runtime, "reader", true)
        .await
        .unwrap();
    assert!(scan.options.ble);
    assert_eq!(scan.options.udp, scan.lan.is_some());
    assert_eq!(scan.address.is_some(), scan.lan.is_some());
    if scan.lan.is_none() {
        println!("No usable stock WLAN. Checking BLE-only device discovery.");
    }
    let observed = timeout(Duration::from_secs(5), async {
        loop {
            let event = scan.events.next_event().await.unwrap();
            if let Some((_, Some(device))) = scan.apply(event)
                && device.has_ble()
                && device.display_name() == Some("fixture-1")
            {
                break;
            }
        }
    })
    .await;
    scan.close().await.unwrap();
    observed.expect("missing BLE fixture");
}

#[tokio::test]
async fn only_a_clean_current_ble_stop_renews_the_offline_scan() {
    for clean in [true, false] {
        let (_dir, runtime, ble) = fixture();
        let mut scan = Scan::open(
            DiscoveryOptions::default(),
            ble.clone(),
            runtime,
            "reader",
            true,
            None,
        )
        .await
        .unwrap();
        let error = timeout(Duration::from_secs(5), async {
            let event = scan.events.next_event().await.unwrap();
            scan.apply(event);
            let generation = ble.generation.lock().unwrap().unwrap();
            // A late stop from a different scan must not mask a real failure.
            ble.tx
                .send(BleEvent::Stopped {
                    generation: BleGeneration(generation.0 - 1),
                })
                .unwrap();
            ble.tx
                .send(if clean {
                    BleEvent::Stopped { generation }
                } else {
                    BleEvent::Failed {
                        generation,
                        link: None,
                        reason: peer_platform::BleFailure::PermissionDenied,
                    }
                })
                .unwrap();
            loop {
                match scan.events.next_event().await {
                    Ok(event) => {
                        scan.apply(event);
                    }
                    Err(error) => break error,
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(scan.renew_after(&error), clean);
        assert!(!scan.renew_after(&error));
        assert!(scan.renew_after(&peer_runtime::Error::Timeout));
        scan.close().await.unwrap();
    }
}

#[tokio::test]
async fn offline_picker_reports_both_advertisement_types_and_stops_cleanly() {
    let (_dir, runtime, ble) = fixture();
    let mut scan = Scan::open(
        DiscoveryOptions::default(),
        ble.clone(),
        runtime,
        "reader",
        true,
        None,
    )
    .await
    .unwrap();
    assert!(scan.lan.is_none() && scan.options.ble && !scan.options.udp);
    let observed = timeout(Duration::from_secs(5), async {
        while scan.rows.len() < 2 {
            let event = scan.events.next_event().await.unwrap();
            scan.apply(event);
        }
    })
    .await;
    let rows = scan.rows.clone();
    for row in &rows {
        assert!(row.has_ble() && !row.has_lan());
        let direct = row.display_name() == Some("fixture-2");
        assert_eq!(row.is_wifi_direct(), direct);
        assert_eq!(scan.enabled(*row), direct);
        assert_eq!(scan.select(row.id().1).is_ok(), direct);
    }
    scan.close().await.unwrap();
    assert!(ble.stopped.load(Ordering::Acquire));
    observed.expect("BLE rows missing without WLAN");
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| row.display_name() == Some("fixture-1"))
    );
    assert!(
        rows.iter()
            .any(|row| row.display_name() == Some("fixture-2"))
    );
}
