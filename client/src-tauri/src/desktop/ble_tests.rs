use super::*;
use crate::host::Model;
use peer_platform::{
    BleCandidate, BleEvent, BleGeneration, BleLinkId, BleRole, CandidateId, D1Hint,
};
use std::{
    collections::BTreeMap,
    io,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

#[derive(Default)]
struct Radio {
    phone: Option<Arc<Radio>>,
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
        let remote = if let Some(phone) = &self.phone {
            let Some(remote) = phone.advertisement.lock().unwrap().clone() else {
                std::thread::sleep(timeout);
                return Ok(None);
            };
            Some(remote)
        } else {
            None
        };
        let Some(generation) = self.scan.lock().unwrap().take() else {
            std::thread::sleep(timeout);
            return Ok(None);
        };
        // A nearby phone in its own discovery round.
        let (hint, name) = remote.unwrap_or_else(|| {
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
            (D1Hint::decode(hint).unwrap(), "Phone".into())
        });
        Ok(Some(BleEvent::CandidateFound {
            generation,
            candidate: BleCandidate {
                id: CandidateId(7),
                rssi: Some(-50),
                connectable: Some(true),
                service_data: Some(hint.bytes().to_vec()),
                manufacturer_data: Some(name.into_bytes()),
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
        handoff: None,
        has_rfcomm: false,
        ble_unavailable: Arc::default(),
        session_paths: None,
    };
    let radio = Arc::new(Radio::default());
    let opens = Arc::new(AtomicUsize::new(0));
    let (mut sdk, sources) = discovery(
        &mut round,
        None,
        Some(network::discovery_only()),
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
    assert!(sources.ble && !sources.udp && !sources.classic);
    assert_eq!(opens.load(Ordering::Relaxed), 0);
    let mut picker = sdk.discover_with_sources(sources).await.unwrap();
    if fail_first {
        assert!(matches!(picker.next().await, Err(Error::Io(_))));
    }
    let device = picker.next().await.unwrap();
    assert!(device.has_ble() && !device.has_lan());
    assert_eq!(device.display_name(), Some("Phone"));
    {
        let mut model = ui.lock().unwrap();
        worker::rows(
            &mut model,
            &runtime,
            &BTreeMap::from([(device.id(), device)]),
        );
        assert!(model.preferences.is_empty());
        assert_eq!(model.peers[0]["paired"], false);
    }
    let (hint, name) = radio.advertisement.lock().unwrap().clone().unwrap();
    assert!(hint.can_pair() && hint.can_accept() && hint.is_p2p());
    assert_eq!(name, "PC");
    assert_eq!(opens.load(Ordering::Relaxed), 1 + usize::from(fail_first));
    // Only selection needs an operational Wi-Fi adapter.
    let Err(error) = picker
        .connect_via(
            device,
            peer_runtime::LinkSelection::new(peer_runtime::PathKind::DirectWifi),
        )
        .await
    else {
        panic!("Wi-Fi is off")
    };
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

#[tokio::test]
async fn paired_phone_name_survives_discovery_loss_and_restart_without_a_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pc = PeerRuntime::open(root.join("pc")).unwrap();
    let phone = PeerRuntime::open(root.join("phone")).unwrap();
    let local = "127.0.0.1:0".parse().unwrap();
    let mut host = phone.host_quic(local).await.unwrap();
    let invitation = host.open_invitation().unwrap();
    let _client = pc
        .client()
        .pair(host.local_addr(), invitation.code())
        .await
        .unwrap();
    let _server = host.accept().await.unwrap();
    let provisioner = phone
        .arm_ble_provisioning(local, pc.peer_id())
        .await
        .unwrap();
    let endpoint = provisioner.local_addr().unwrap();
    let client = pc.client();
    tokio::try_join!(
        provisioner.provision(),
        client.provision_ble_psk(endpoint, phone.peer_id())
    )
    .unwrap();
    let route = || peer_runtime::bootstrap::ConnectionRoute::WifiDirect(network::discovery_only());
    let sources = DiscoverySources {
        ble: true,
        udp: false,
        classic: false,
    };
    let radio = Arc::new(Radio::default());
    let mut advertiser = PeerSdk::new(phone.clone(), radio.clone(), route())
        .with_device_name("Phone")
        .unwrap();
    let _advertising = advertiser.discover_with_sources(sources).await.unwrap();
    let receiver = Arc::new(Radio {
        phone: Some(radio),
        ..Radio::default()
    });
    let mut sdk = PeerSdk::new(pc.clone(), receiver, route());
    let mut picker = sdk.discover_with_sources(sources).await.unwrap();
    let device = tokio::time::timeout(Duration::from_secs(6), picker.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(device.possible_peer(), Some(phone.peer_id()));
    sdk.stop_discovery().await.unwrap();
    advertiser.stop_discovery().await.unwrap();

    let mut model = Model::load(root).unwrap();
    let observed = BTreeMap::from([(device.id(), device)]);
    worker::rows(&mut model, &pc, &observed);
    assert_eq!(model.peers[0]["online"], true);
    assert_eq!(model.peers[0]["name"], "Phone");
    model.last_seen.clear();
    worker::rows(&mut model, &pc, &BTreeMap::new());
    assert_eq!(model.peers[0]["online"], false);
    assert_eq!(model.peers[0]["name"], "Phone");
    drop(model);

    let mut restored = Model::load(root).unwrap();
    worker::rows(&mut restored, &pc, &BTreeMap::new());
    assert_eq!(restored.peers[0]["name"], "Phone");
    assert_eq!(restored.peers[0]["auto"], false);
}
