//! On-device regression. Uses a private pair on 127/8, a synthetic source
//! and an intentionally slow converter. Never opens a user notebook.
use super::*;
use crate::{
    app::discovery::Scan,
    ipc::{Op, Server},
};
use demo_core::{Config, Session, Update};
use peer_platform::{LeaseLoss, LocalInterfaceLease, PathKind, Socket};
use peer_runtime::{DiscoveryOptions, PeerRuntime, PeerSdk, bootstrap::SpakeInvitation};
use std::{
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket},
    os::unix::fs::PermissionsExt,
    sync::Arc,
};
use tokio::time::timeout;

struct Local(Ipv4Addr, LeaseLoss);
impl LocalInterfaceLease for Local {
    fn path_kind(&self) -> PathKind {
        PathKind::Lan
    }
    fn local_addr(&self) -> IpAddr {
        self.0.into()
    }
    fn interface_index(&self) -> u32 {
        1
    }
    fn loss(&self) -> &LeaseLoss {
        &self.1
    }
    fn tcp_socket(&self) -> io::Result<Socket> {
        let fd = rustix::net::socket(
            rustix::net::AddressFamily::INET,
            rustix::net::SocketType::STREAM,
            None,
        )?;
        let socket = Socket::from(TcpStream::from(fd));
        socket.bind(&SocketAddr::from((self.0, 0)).into())?;
        Ok(socket)
    }
    fn tcp_listener(&self, port: u16) -> io::Result<TcpListener> {
        TcpListener::bind((self.0, port))
    }
    fn udp_socket(&self, port: u16) -> io::Result<UdpSocket> {
        UdpSocket::bind((self.0, port))
    }
    fn close(&self) -> io::Result<()> {
        self.1.mark_lost();
        Ok(())
    }
}

fn sdk(runtime: &PeerRuntime, side: u8, port: u16) -> (PeerSdk, Arc<Local>) {
    let address = |i| Ipv4Addr::new(127, 0, 0, i);
    let lease = Arc::new(Local(address(side), LeaseLoss::default()));
    let sdk = PeerSdk::lan(runtime.clone(), lease.clone(), 8)
        .with_udp_discovery_target(SocketAddrV4::new(address(3 - side), port));
    (sdk, lease)
}

const LAN: DiscoveryOptions = DiscoveryOptions {
    ble: false,
    udp: true,
};

// Exercise the real LAN discovery roles on ARM without touching Kindle radios.
// A phone starts both new pairs. Only the Scribe may display the PIN.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn phone_initiated_pair_prompts_again_after_acknowledged_forget() {
    use demo_core::ForgetQueue;
    use peer_platform::{BleRole, D1Authentication};
    use peer_runtime::DiscoveryEvent;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = tempfile::tempdir().unwrap();
    let reader = PeerRuntime::open_compact(root.path().join("reader")).unwrap();
    let phone = PeerRuntime::open_compact(root.path().join("phone")).unwrap();
    let left = ForgetQueue::open(&root.path().join("reader")).unwrap();
    let right = ForgetQueue::open(&root.path().join("phone")).unwrap();
    let displayed = Arc::new(AtomicUsize::new(0));
    for removing in [false, true, false] {
        let port = UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let shown = displayed.clone();
        let mut ks = sdk(&reader, 1, port).0.with_pairing(move |role, _, _| {
            assert_eq!(role, BleRole::Peripheral);
            shown.fetch_add(1, Ordering::Relaxed);
            SpakeInvitation::new("047138", Duration::from_secs(20)).map_err(io::Error::other)
        });
        let mut mobile = sdk(&phone, 2, port).0.with_pairing(|role, _, _| {
            assert_eq!(role, BleRole::Central);
            SpakeInvitation::new("047138", Duration::from_secs(20)).map_err(io::Error::other)
        });
        if removing {
            right.request(reader.peer_id()).unwrap();
        }
        let mut incoming = ks.discover_with_options(LAN).await.unwrap();
        let mut nearby = mobile.discover_with_options(LAN).await.unwrap();
        let (a, b) = timeout(Duration::from_secs(15), async {
            let selected = nearby.next().await.unwrap();
            tokio::join!(
                async {
                    loop {
                        if let DiscoveryEvent::Upsert(row) = incoming.next_event().await.unwrap()
                            && row.incoming()
                        {
                            assert_eq!(
                                matches!(row.authentication(), D1Authentication::Pair),
                                !removing
                            );
                            break ks.connect(row).await.unwrap();
                        }
                    }
                },
                async { mobile.connect(selected).await.unwrap() }
            )
        })
        .await
        .unwrap();
        if removing {
            let config = |platform: &str| Config {
                platform: platform.into(),
                network: "auto".into(),
                central: platform == "android",
                nonce: [0; 4],
                remote: None,
                inbox: root.path().into(),
                kindle: platform == "kindle",
                disrupted: false,
            };
            let (x, y) = tokio::join!(
                Session::start_managed(a.peer().clone(), config("kindle"), None, None, &left),
                Session::start_managed(b.peer().clone(), config("android"), None, None, &right),
            );
            assert!(x.unwrap().is_none() && y.unwrap().is_none());
        }
        let (x, y) = tokio::join!(a.shutdown(), b.shutdown());
        x.unwrap();
        y.unwrap();
        if removing {
            for (queue, runtime, peer) in [
                (&left, &reader, phone.peer_id()),
                (&right, &phone, reader.peer_id()),
            ] {
                assert_eq!(queue.confirmed(), vec![peer]);
                runtime.revoke(peer).await.unwrap();
                queue.finish(peer).unwrap();
            }
        }
    }
    assert_eq!(displayed.load(Ordering::Relaxed), 2);
}

async fn fixture_scan(runtime: &PeerRuntime, port: u16) -> Scan {
    let (mut sdk, lan) = sdk(runtime, 1, port);
    let events = sdk.discover_with_options(LAN).await.unwrap();
    Scan {
        sdk,
        options: LAN,
        events,
        rows: vec![],
        lan: Some(lan),
        address: None,
        ble_ended: Arc::default(),
        cancelled: Arc::default(),
        prompt: Arc::default(),
    }
}

#[test]
#[ignore = "requires an empty mercury-test.* directory on a Scribe"]
fn device_slow_export() {
    let cwd = std::env::current_dir().unwrap();
    assert!(
        cwd.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("mercury-test.")
    );
    assert_eq!(HOME, ".");
    fs::create_dir("runtime").unwrap();
    fs::create_dir("receiver").unwrap();
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .build()
            .unwrap(),
    );
    rt.block_on(async {
        let server = Server::start(Path::new(HOME)).unwrap();
        store::init().unwrap();
        let mut app = App::open(server, rt.clone(), 0).unwrap();
        app.services.export = true;
        timeout(Duration::from_secs(65), run(&mut app))
            .await
            .unwrap();
        app.cleanup().await.unwrap();
    });
}

async fn run(app: &mut App) {
    let peer = PeerRuntime::open_compact("receiver").unwrap();
    let port = UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let invite = |_, _: Instant, _: &dyn Fn() -> bool| {
        Ok(SpakeInvitation::new("351296", Duration::from_secs(20)).unwrap())
    };
    let mut a = sdk(&app.runtime, 1, port).0.with_pairing(invite);
    let mut b = sdk(&peer, 2, port).0.with_pairing(invite);
    let mut picker = a.discover_with_options(LAN).await.unwrap();
    b.discover_with_options(LAN).await.unwrap();
    let row = picker.next().await.unwrap();
    let (here, there) = tokio::join!(a.connect(row), b.accept());
    let (here, there) = (here.unwrap(), there.unwrap());
    let (x, y) = tokio::join!(here.close(), there.close());
    x.unwrap();
    y.unwrap();
    assert!(app.runtime.is_pinned(peer.peer_id()));
    println!("isolated loopback pair ready");
    let mut remote = sdk(&peer, 2, port).0;
    remote.discover_with_options(LAN).await.unwrap();
    let receiver = tokio::spawn(async move {
        let link = remote.accept().await.unwrap();
        let config = Config {
            platform: "windows".into(),
            network: "auto".into(),
            central: false,
            nonce: [0; 4],
            remote: None,
            inbox: "receiver".into(),
            kindle: false,
            disrupted: false,
        };
        let mut session = Session::start(link.peer().clone(), config).await.unwrap();
        let started = Instant::now();
        let Some(Update::Offer(offer)) = timeout(Duration::from_secs(6), session.next())
            .await
            .unwrap()
        else {
            panic!("expected offer")
        };
        println!("offer after {} ms", started.elapsed().as_millis());
        session.command(Command::Accept(offer.id.clone())).unwrap();
        let mut opened = false;
        let mut streaming = false;
        let mut verifying = false;
        loop {
            match session.next().await {
                Some(Update::Saved(path)) => {
                    assert!(verifying);
                    assert_eq!(
                        fs::read(path).unwrap(),
                        include_bytes!("../../../../protocol/book-v1/pdf.bin")
                    );
                    break;
                }
                Some(Update::Progress { .. }) => {}
                Some(Update::OpeningPipe { id }) => {
                    assert_eq!(id, offer.id);
                    opened = true;
                }
                Some(Update::Streaming { id, offset: 0 }) => {
                    assert_eq!(id, offer.id);
                    assert!(opened);
                    streaming = true;
                }
                Some(Update::Verifying { id }) => {
                    assert_eq!(id, offer.id);
                    assert!(streaming);
                    verifying = true;
                }
                other => panic!("unexpected receive: {other:?}"),
            }
        }
        (link, session)
    });

    let mut scan = fixture_scan(&app.runtime, port).await;
    let event = scan.events.next_event().await.unwrap();
    let (row, _) = scan.apply(event).unwrap();
    app.radio.send_scan(scan);
    fs::write(
        "sample",
        include_bytes!("../../../../protocol/book-v1/pdf.bin"),
    )
    .unwrap();
    fs::write("mercury-kfx", "#!/bin/sh\nsleep 10\ncat \"$2\" > \"$3\"\necho '{\"pages\":1,\"damaged\":[1],\"unlocated\":0}'\n").unwrap();
    fs::set_permissions("mercury-kfx", fs::Permissions::from_mode(0o700)).unwrap();
    app.tasks.source = Some(export::fixture(Path::new("sample")));
    app.perform(Op::Select { row }).await.unwrap();
    assert_eq!(app.tasks.target, Some(peer.peer_id()));
    assert!(app.radio.scan().is_some());
    app.perform(Op::SendExport {
        mode: None,
        pages: None,
    })
    .await
    .unwrap();
    let stopped_operation = app.tasks.export_operation.unwrap();
    app.cancel(stopped_operation).await.unwrap();
    let cancelled = app.tasks.worker.as_mut().unwrap().await.unwrap();
    app.finish_export(cancelled).await.unwrap();
    assert!(!app.tasks.reserved() && app.tasks.lease.is_none());
    assert!(app.tasks.active.is_none());
    // Normal PDFs need no warning. Hold back discovery to exercise both
    // cancellation and an offline target without waiting on a real network.
    app.close_scan().await.unwrap();
    let converter = fs::read("mercury-kfx").unwrap();
    fs::write(
        "mercury-kfx",
        "#!/bin/sh\ncat \"$2\" > \"$3\"\necho '{\"pages\":1,\"damaged\":[],\"unlocated\":0}'\n",
    )
    .unwrap();
    for expire in [false, true] {
        app.tasks.source = Some(export::fixture(Path::new("sample")));
        app.export_target(peer.peer_id(), "test".into())
            .await
            .unwrap();
        app.perform(Op::SendExport {
            mode: None,
            pages: None,
        })
        .await
        .unwrap();
        let result = app.tasks.worker.as_mut().unwrap().await.unwrap();
        app.finish_export(result).await.unwrap();
        let pending = app.tasks.ready.as_mut().unwrap();
        let spool = pending.product.dir.path().to_owned();
        if expire {
            pending.since -= Duration::from_secs(31);
            app.connect_export().await.unwrap();
        } else {
            let operation = app.tasks.export_operation.unwrap();
            app.cancel(stopped_operation).await.unwrap();
            assert!(app.tasks.ready.is_some());
            app.cancel(operation).await.unwrap();
        }
        assert!(!spool.exists() && !app.tasks.reserved());
        assert!(app.radio.idle() && app.tasks.lease.is_none());
    }
    println!("cancelled and offline exports cleaned up");
    fs::write("mercury-kfx", converter).unwrap();
    app.tasks.source = Some(export::fixture(Path::new("sample")));
    app.export_target(peer.peer_id(), "test".into())
        .await
        .unwrap();
    let start = Instant::now();
    app.perform(Op::SendExport {
        mode: None,
        pages: None,
    })
    .await
    .unwrap();
    for _ in 0..9 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        app.check_hardware().await.unwrap();
        assert!(app.radio.idle() && app.tasks.worker.is_some());
    }
    let converted = app.tasks.worker.as_mut().unwrap().await.unwrap().unwrap();
    println!("prepared after {} ms", start.elapsed().as_millis());
    assert!(start.elapsed() >= Duration::from_secs(10));
    assert!(!converted.authorized([0; 32]));
    let tmp = converted.dir.path().to_owned();
    app.finish_export(Ok(converted)).await.unwrap();
    assert!(app.tasks.warning.is_some() && app.tasks.ready.is_none());
    app.tasks.detach();
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert!(app.radio.idle());
    let operation = app.tasks.export_operation.unwrap();
    app.perform(Op::ConfirmExport {
        operation: stopped_operation,
        allow: false,
    })
    .await
    .unwrap();
    assert!(app.tasks.warning.is_some());
    app.perform(Op::ConfirmExport {
        operation,
        allow: true,
    })
    .await
    .unwrap();
    assert!(app.tasks.ready.is_some() && app.radio.idle());
    app.radio.send_scan(fixture_scan(&app.runtime, port).await);
    let crate::app::radio::Input::Discovery(event) = app.radio.next().await else {
        panic!("expected discovery");
    };
    app.discovery(event).await.unwrap();
    app.connect_export().await.unwrap();
    let crate::app::radio::Input::Connecting(result) = app.radio.next().await else {
        panic!("expected connection");
    };
    app.connection(result).await.unwrap();
    assert!(app.tasks.active.is_some() && app.tasks.ready.is_none());
    let mut awaited_receipt = false;
    loop {
        let update = match app.radio.next().await {
            crate::app::radio::Input::Connected(update) => update,
            // Advertising and file progress are independent. As in drive(),
            // publish the new service state without advancing the file FSM.
            crate::app::radio::Input::PresenceChanged => {
                app.publish_services().await.unwrap();
                continue;
            }
            _ => panic!("expected session update"),
        };
        let sent = matches!(update, Some(Update::Sent(_)));
        let receipt = matches!(update, Some(Update::AwaitingReceipt { .. }));
        assert!(
            matches!(
                update,
                Some(
                    Update::Waiting
                        | Update::OpeningPipe { .. }
                        | Update::Streaming { .. }
                        | Update::Progress { .. }
                        | Update::AwaitingReceipt { .. }
                        | Update::Sent(_)
                )
            ),
            "{update:?}"
        );
        app.update(update).await.unwrap();
        if receipt {
            assert_eq!(
                app.radio.connected().unwrap().file.stage().unwrap().1,
                "awaiting_receipt"
            );
            awaited_receipt = true;
        }
        if sent {
            assert!(awaited_receipt);
            break;
        }
    }
    assert!(!tmp.exists() && app.tasks.active.is_none());
    assert!(!app.radio.connected().unwrap().file.busy());
    let (link, session) = receiver.await.unwrap();
    let (local, remote) = tokio::join!(app.close_radio(), async {
        session.shutdown().await;
        link.shutdown().await
    });
    local.unwrap();
    remote.unwrap();
    app.runtime.revoke(peer.peer_id()).await.unwrap();
    peer.revoke(app.runtime.peer_id()).await.unwrap();
    assert!(app.runtime.paired_peers().is_empty() && peer.paired_peers().is_empty());
    println!("saved bytes match, spool and test pairing cleared");
}
