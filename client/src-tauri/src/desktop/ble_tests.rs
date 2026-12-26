use super::*;
use crate::host::Model;
use peer_platform::{
    BleCandidate, BleEvent, BleGeneration, BleLinkId, BleRole, CandidateId, D1Hint,
};
use std::{
    io,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

#[derive(Default)]
struct Radio {
    scan: Mutex<Option<BleGeneration>>,
    advertisement: Mutex<Option<(D1Hint, String)>>,
    stops: AtomicUsize,
}

impl BleDriver for Radio {
    fn roles(&self) -> Vec<BleRole> {
        vec![BleRole::Central, BleRole::Peripheral]
    }
    fn supports_confirmed_stop(&self) -> bool {
        true
    }
    fn supports_dual_discovery(&self) -> bool {
        true
    }
    fn start_discovery_scan(&self, generation: BleGeneration) -> io::Result<()> {
        *self.scan.lock().unwrap() = Some(generation);
        Ok(())
    }
    fn start_named_discovery_advertising(
        &self,
        _: BleGeneration,
        hint: [u8; 10],
        name: Option<&str>,
    ) -> io::Result<()> {
        *self.advertisement.lock().unwrap() =
            Some((D1Hint::decode(hint)?, name.unwrap_or_default().into()));
        Ok(())
    }
    fn next_event(&self, timeout: Duration) -> io::Result<Option<BleEvent>> {
        let Some(generation) = self.scan.lock().unwrap().take() else {
            std::thread::sleep(timeout);
            return Ok(None);
        };
        // A nearby phone in its own discovery round.
        let mut hint = self
            .advertisement
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .0
            .bytes();
        hint[1] = D1Hint::connectable_flags(true, true);
        hint[2] ^= 1;
        Ok(Some(BleEvent::CandidateFound {
            generation,
            candidate: BleCandidate {
                id: CandidateId(7),
                rssi: Some(-50),
                connectable: Some(true),
                service_data: Some(hint.to_vec()),
                manufacturer_data: Some(b"Phone".to_vec()),
            },
        }))
    }
    fn stop(&self, _: BleGeneration) -> io::Result<()> {
        self.stops.fetch_add(1, Ordering::Relaxed);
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

async fn discover_without_wifi(fail_first: bool) {
    let root = tempfile::tempdir().unwrap();
    let ui = Arc::new(Mutex::new(
        Model::load_named(root.path(), "PC".into()).unwrap(),
    ));
    let runtime = PeerRuntime::open(root.path().join("identity")).unwrap();
    let mut round = Round {
        paths: Default::default(),
        ui: &ui,
        runtime: &runtime,
        foreground: true,
        name: "PC".into(),
        established: false,
        cleanup_ok: true,
    };
    let radio = Arc::new(Radio::default());
    let opens = Arc::new(AtomicUsize::new(0));
    let (mut sdk, options) = discovery(
        &mut round,
        None,
        {
            let radio = radio.clone();
            let opens = opens.clone();
            move || {
                if opens.fetch_add(1, Ordering::Relaxed) == 0 && fail_first {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                Ok(radio.clone())
            }
        },
        |_, _| {
            network::DirectAdapter::Off.for_handoff()?;
            unreachable!()
        },
    )
    .unwrap();
    assert!(options.ble && !options.udp);
    assert_eq!(opens.load(Ordering::Relaxed), 0);
    let mut picker = sdk.discover_with_options(options).await.unwrap();
    if fail_first {
        assert!(matches!(picker.next().await, Err(Error::Io(_))));
    }
    let device = picker.next().await.unwrap();
    assert!(device.has_ble() && !device.has_lan());
    assert_eq!(device.display_name(), Some("Phone"));
    let (hint, name) = radio.advertisement.lock().unwrap().clone().unwrap();
    assert!(hint.can_pair() && hint.can_accept() && hint.is_p2p());
    assert_eq!(name, "PC");
    assert_eq!(opens.load(Ordering::Relaxed), 1 + usize::from(fail_first));
    // Only selection needs an operational Wi-Fi adapter.
    let error = picker.connect(device).await.err().expect("Wi-Fi is off");
    assert!(matches!(error.root_cause(), Error::Io(e) if e.kind() == io::ErrorKind::NetworkDown));
    sdk.stop_discovery().await.unwrap();
    assert_eq!(radio.stops.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn wifi_off_preserves_ble_advertising_and_scanning() {
    tokio::time::timeout(Duration::from_secs(6), discover_without_wifi(false))
        .await
        .unwrap();
}

#[tokio::test]
async fn transient_radio_failure_reopens_ble_without_lan() {
    tokio::time::timeout(Duration::from_secs(6), discover_without_wifi(true))
        .await
        .unwrap();
}
