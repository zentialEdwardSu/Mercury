//! Force real disconnects; no radio, persistent identities or shared inbox.
use mercury_core::{Command, Config, Recovery, Session, Update};
use peer_runtime::{ConnectedPeer, PeerRuntime, TransportPolicy};
use serde_json::Value;
use std::{fs, path::Path, time::Duration};
use tokio::time::timeout;

async fn next(s: &mut Session) -> Update {
    loop {
        let event = timeout(Duration::from_secs(10), s.next())
            .await
            .unwrap()
            .unwrap();
        if !event.is_activity() {
            return event;
        }
    }
}

async fn query(p: &ConnectedPeer, v: &Value) -> Value {
    serde_json::from_slice(&p.call(serde_json::to_vec(v).unwrap()).await.unwrap()).unwrap()
}

fn config(root: &Path, sending: bool) -> Config {
    Config {
        platform: if sending { "android" } else { "windows" }.into(),
        network: "auto".into(),
        central: sending,
        nonce: [0; 4],
        remote: None,
        inbox: root.join(if sending { "phone" } else { "inbox" }),
        kindle: false,
        disrupted: false,
    }
}

async fn interrupt(policy: TransportPolicy, changed: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("payload.bin");
    let tail = root.join("next.txt");
    let bytes: Vec<_> = (0..16 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    fs::write(&file, &bytes).unwrap();
    fs::write(&tail, b"next").unwrap();
    let a = PeerRuntime::open(root.join("a")).unwrap();
    let b = PeerRuntime::open(root.join("b")).unwrap();
    let mut host = b.host_quic("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let invite = host.open_invitation().unwrap();
    let first = a
        .client()
        .pair(host.local_addr(), invite.code())
        .await
        .unwrap();
    let other = host.accept().await.unwrap();
    first.close();
    tokio::join!(first.wait_closed(), other.wait_closed());
    let cache = Recovery::default();
    let mut retry = None;
    let mut saved = None;
    let mut retained = 0;
    for round in 0..3 {
        let link = a
            .client()
            .connect_with_policy(host.local_addr(), b.peer_id(), policy)
            .await
            .unwrap();
        let remote = host.accept().await.unwrap();
        let (tx, rx) = tokio::join!(
            Session::start_recoverable(link.clone(), config(root, true), None, Recovery::default()),
            Session::start_recoverable(remote.clone(), config(root, false), None, cache.clone()),
        );
        let (mut tx, mut rx) = (tx.unwrap(), rx.unwrap());
        let files = vec![file.clone(), tail.clone()];
        match round {
            0 => {
                tx.command(Command::Batch(files)).unwrap();
                let Update::BatchOffer { summary, .. } = next(&mut rx).await else {
                    panic!("missing batch")
                };
                rx.command(Command::Accept(summary.id)).unwrap();
                let Update::Receiving(o) = next(&mut rx).await else {
                    panic!("missing item")
                };
                saved = Some(o);
                assert!(matches!(rx.next().await, Some(Update::OpeningPipe { .. })));
                assert!(matches!(
                    rx.next().await,
                    Some(Update::Streaming { offset: 0, .. })
                ));
                let u = rx.next().await.unwrap();
                assert!(
                    matches!(u, Update::Progress { bytes, .. } if bytes > 0),
                    "{u:?}"
                );
                link.close();
                let failure = next(&mut tx).await;
                assert!(
                    matches!(failure, Update::TransferError(ref reason) if reason == "interrupted"),
                    "{failure:?}"
                );
                retry = tx.take_retry();
                assert!(retry.is_some());
                let paused = next(&mut rx).await;
                assert!(
                    matches!(paused, Update::TransferError(ref reason) if reason == "interrupted"),
                    "{paused:?}"
                );
                let part = fs::read_dir(root.join("inbox"))
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap();
                retained = part.metadata().unwrap().len();
                assert!(retained > 0 && retained < bytes.len() as u64);
                assert!(!root.join("inbox/payload.bin").exists());
                eprintln!("retained {retained} bytes");
            }
            1 => {
                let mut bad = serde_json::to_value(saved.as_ref().unwrap()).unwrap();
                bad["op"] = "file.resume".into();
                bad["v"] = 3.into();
                bad["name"] = "different.bin".into();
                assert_eq!(query(&link, &bad).await["error"], "mismatch");
                if changed {
                    fs::write(&file, b"changed").unwrap();
                }
                tx.command(Command::Resume(files, retry.take().unwrap()))
                    .unwrap();
                if changed {
                    assert!(
                        matches!(next(&mut tx).await,Update::TransferError(e) if e=="mismatch")
                    );
                    assert!(tx.take_retry().is_none());
                    tokio::join!(tx.shutdown(), rx.shutdown());
                    return;
                }
                let Update::Offer(offer) = next(&mut rx).await else {
                    panic!("resume not offered")
                };
                assert_eq!(&offer, saved.as_ref().unwrap());
                rx.command(Command::Accept(offer.id)).unwrap();
                assert!(matches!(rx.next().await, Some(Update::OpeningPipe { .. })));
                assert!(
                    matches!(rx.next().await, Some(Update::Streaming { offset, .. }) if offset == retained)
                );
                let u = rx.next().await.unwrap();
                assert!(
                    matches!(u, Update::Progress {bytes,..} if bytes>retained),
                    "{u:?}"
                );
                let Update::Saved(dest) = next(&mut rx).await else {
                    panic!("missing save")
                };
                assert_eq!(fs::read(dest).unwrap(), bytes);
                assert!(matches!(next(&mut tx).await, Update::Sent(_)));
                let Update::Offer(o) = next(&mut rx).await else {
                    panic!("missing suffix")
                };
                assert_eq!(o.name, "next.txt");
                rx.command(Command::Accept(o.id.clone())).unwrap();
                assert!(matches!(next(&mut rx).await, Update::Saved(_)));
                assert!(matches!(next(&mut tx).await, Update::Sent(_)));
                saved = Some(o);
            }
            _ => {
                let mut req = serde_json::to_value(saved.take().unwrap()).unwrap();
                req["op"] = "file.resume".into();
                req["v"] = 3.into();
                let receipt = query(&link, &req).await;
                assert_eq!(receipt["state"], "saved");
                assert_eq!(receipt["sha256"], req["sha256"]);
                assert_eq!(fs::read_dir(root.join("inbox")).unwrap().count(), 2);
            }
        }
        tokio::join!(tx.shutdown(), rx.shutdown());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconnect_continues_at_confirmed_prefix() {
    for policy in [TransportPolicy::TcpOnly, TransportPolicy::QuicOnly] {
        timeout(Duration::from_secs(35), interrupt(policy, false))
            .await
            .unwrap();
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn modified_queue_cannot_be_replayed() {
    timeout(
        Duration::from_secs(35),
        interrupt(TransportPolicy::TcpOnly, true),
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn nonrecoverable_disconnect_mid_payload_is_not_an_unknown_commit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = PeerRuntime::open(root.join("a")).unwrap();
    let b = PeerRuntime::open(root.join("b")).unwrap();
    let mut host = b.host_quic("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let invite = host.open_invitation().unwrap();
    let link = a
        .client()
        .pair(host.local_addr(), invite.code())
        .await
        .unwrap();
    let remote = host.accept().await.unwrap();
    let (tx, rx) = tokio::join!(
        Session::start(link.clone(), config(root, true)),
        Session::start(remote, config(root, false)),
    );
    let (mut tx, mut rx) = (tx.unwrap(), rx.unwrap());
    let path = root.join("partial.bin");
    fs::File::create(&path)
        .unwrap()
        .set_len(32 * 1024 * 1024)
        .unwrap();
    tx.command(Command::File(path)).unwrap();
    let Update::Offer(offer) = next(&mut rx).await else {
        panic!("missing offer")
    };
    rx.command(Command::Accept(offer.id)).unwrap();
    timeout(Duration::from_secs(10), async {
        assert!(matches!(rx.next().await, Some(Update::OpeningPipe { .. })));
        assert!(matches!(rx.next().await, Some(Update::Streaming { .. })));
        assert!(matches!(rx.next().await, Some(Update::Progress { bytes, size, .. }) if bytes > 0 && bytes < size));
        link.close();
        let failed = next(&mut tx).await;
        assert!(matches!(&failed, Update::TransferError(e) if e == "io"), "{failed:?}");
        assert!(tx.take_retry().is_none());
        assert!(matches!(next(&mut rx).await, Update::TransferError(_)));
        tokio::join!(tx.shutdown(), rx.shutdown());
    }).await.unwrap();
    assert!(!root.join("inbox/partial.bin").exists());
}

// A connected but stalled data pipe is distinct from both a dead peer and
// a long-running healthy transfer. Leave control keepalives enabled.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "waits through the real data inactivity deadline"]
async fn stalled_pipe_keeps_its_prefix() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = PeerRuntime::open(root.join("a")).unwrap();
    let b = PeerRuntime::open(root.join("b")).unwrap();
    let mut host = b.host_quic("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let invite = host.open_invitation().unwrap();
    let link = a
        .client()
        .pair(host.local_addr(), invite.code())
        .await
        .unwrap();
    let remote = host.accept().await.unwrap();
    let cache = Recovery::default();
    let (tx, rx) = tokio::join!(
        Session::start(link.clone(), config(root, true)),
        Session::start_recoverable(remote, config(root, false), None, cache.clone()),
    );
    let (tx, mut rx) = (tx.unwrap(), rx.unwrap());
    let id = "ef".repeat(16);
    let offer = serde_json::json!({"v":3,"op":"file.offer","id":id,"kind":"file","name":"pause.bin",
        "size":6,"sha256":hex::encode(Sha256::digest(b"abcdef"))});
    let (answer, ()) = tokio::join!(query(&link, &offer), async {
        assert!(matches!(next(&mut rx).await, Update::Offer(_)));
        rx.command(Command::Accept(id.clone())).unwrap();
    });
    assert_eq!(answer["ok"], true);
    let mut stream = link
        .open_pipe(&format!("mercury.file.v3/{id}"))
        .await
        .unwrap();
    stream.write_all(b"abc").await.unwrap();
    assert!(matches!(rx.next().await, Some(Update::OpeningPipe { .. })));
    assert!(matches!(
        rx.next().await,
        Some(Update::Streaming { offset: 0, .. })
    ));
    assert!(matches!(
        rx.next().await,
        Some(Update::Progress { bytes: 3, .. })
    ));
    let start = std::time::Instant::now();
    let event = timeout(Duration::from_secs(70), rx.next()).await.unwrap();
    assert!(
        matches!(event,Some(Update::TransferError(ref e)) if e=="interrupted"),
        "{event:?}"
    );
    assert!(start.elapsed() >= Duration::from_secs(58));
    let part = fs::read_dir(root.join("inbox"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(&part).unwrap(), b"abc");
    tokio::join!(tx.shutdown(), rx.shutdown());
    drop(cache);
    assert!(!part.exists());
}
