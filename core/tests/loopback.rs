use demo_core::{Command, Config, Session, Update};
use peer_runtime::{Carrier, ConnectedPeer, Event, PeerRuntime, TransportPolicy};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, time::Duration};
use tokio::time::timeout;

async fn next(s: &mut Session) -> Update {
    loop {
        let u = timeout(Duration::from_secs(8), s.next())
            .await
            .unwrap()
            .unwrap();
        if !u.is_activity() {
            return u;
        }
    }
}
async fn request(p: &ConnectedPeer, v: Value) -> Value {
    let res = p.call(v.to_string().into_bytes()).await.unwrap();
    serde_json::from_slice(&res).unwrap()
}
async fn transfer(sender: &mut Session, receiver: &mut Session, path: &Path) {
    transfer_command(sender, receiver, path, Command::File(path.to_owned())).await;
}

async fn transfer_command(
    sender: &mut Session,
    receiver: &mut Session,
    path: &Path,
    command: Command,
) {
    sender.command(command).unwrap();
    let Update::Offer(offer) = next(receiver).await else {
        panic!("no offer")
    };
    receiver.command(Command::Accept(offer.id)).unwrap();
    let saved = next(receiver).await;
    let Update::Saved(dest) = saved else {
        panic!("receive {saved:?}")
    };
    assert_eq!(fs::read(dest).unwrap(), fs::read(path).unwrap());
    let sent = next(sender).await;
    assert!(matches!(sent, Update::Sent(_)), "{sent:?}");
}

async fn hostile(p: &ConnectedPeer, receiver: &mut Session, inbox: &Path) {
    let id = "00".repeat(16);
    assert!(p.open_pipe(&format!("mercury.file.v3/{id}")).await.is_err());
    let before = fs::read_dir(inbox).unwrap().count();
    // A grant owns the session even between the approval and first file.
    // An out-of-order file invalidates it. The original first item must
    // prompt again and cannot reuse that stale authorization.
    let file = |id: &str, name: &str| {
        json!({"id":id.repeat(16),"kind":"pdf",
        "size":100,"name":name,"sha256":"1".repeat(64)})
    };
    let a = file("da", "first.pdf");
    let b = file("db", "second.pdf");
    approve_batch(p, receiver, &"dc".repeat(16), json!([a, b])).await;
    receiver.command(Command::Batch(Vec::new())).unwrap();
    assert!(matches!(next(receiver).await, Update::Error(e) if e=="busy"));
    let submit = |mut f: Value| {
        f["v"] = 3.into();
        f["op"] = "file.offer".into();
        request(p, f)
    };
    assert_eq!(submit(b).await["error"], "mismatch");
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="mismatch"));
    let (reply, ()) = tokio::join!(submit(a), async {
        let Update::Offer(o) = next(receiver).await else {
            panic!("grant should be revoked")
        };
        receiver.command(Command::Reject(o.id)).unwrap();
    });
    assert_eq!(reply["error"], "rejected");
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="rejected"));
    let rejected = json!({"v":3,"id":"ac".repeat(16),"op":"file.offer","kind":"pdf",
        "size":100,"name":"test.pdf","sha256":"1".repeat(64)});
    let (answer, ()) = tokio::join!(request(p, rejected.clone()), async {
        let Update::Offer(o) = next(receiver).await else {
            panic!("missing offer")
        };
        receiver.command(Command::Reject(o.id)).unwrap();
    });
    assert_eq!(answer["error"], "rejected");
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e == "rejected"));
    receiver.command(Command::Accept("ac".repeat(16))).unwrap();
    assert_eq!(request(p, rejected).await["error"], "conflict");
    let status = request(p, json!({"v":3,"id":"ac".repeat(16),"op":"file.status"})).await;
    assert_eq!(status["error"], "rejected");
    // The actor has admitted an incoming offer but its update has not yet
    // reached the host. A cancel from the last visible exchange cannot own it.
    let fresh = file("df", "new.pdf");
    let (reply, ()) = tokio::join!(submit(fresh.clone()), async {
        let query = json!({"v":3,"op":"file.status","id":fresh["id"]});
        while request(p, query.clone()).await["state"] != "receiving" {
            tokio::task::yield_now().await;
        }
        receiver.command(Command::Cancel).unwrap();
        let Update::Offer(o) = next(receiver).await else {
            panic!("missing new offer")
        };
        receiver.command(Command::Reject(o.id)).unwrap();
    });
    assert_eq!(reply["error"], "rejected");
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="rejected"));

    // A route-invalid offer is still a mismatch against the grant even if
    // it would fail policy as a standalone offer.
    let other = file("dd", "different.pdf");
    approve_batch(p, receiver, &"de".repeat(16), json!([other])).await;
    let mut wrong_kind = other.clone();
    wrong_kind["kind"] = "file".into();
    assert_eq!(submit(wrong_kind).await["error"], "mismatch");
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="mismatch"));
    let (answer, ()) = tokio::join!(submit(other.clone()), async {
        let Update::Offer(o) = next(receiver).await else {
            panic!("grant remained active after a mismatched kind")
        };
        receiver.command(Command::Reject(o.id)).unwrap();
    });
    assert_eq!(answer["error"], "rejected");
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="rejected"));

    // A delayed offer from a previous exchange must also consume the grant.
    let expected = file("d5", "expected.pdf");
    approve_batch(p, receiver, &"d6".repeat(16), json!([expected])).await;
    assert_eq!(submit(other).await["error"], "mismatch");
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="mismatch"));
    let (answer, ()) = tokio::join!(submit(expected), async {
        let Update::Offer(o) = next(receiver).await else {
            panic!("prior offer must invalidate consent")
        };
        receiver.command(Command::Reject(o.id)).unwrap();
    });
    assert_eq!(answer["error"], "rejected");
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="rejected"));

    // The sender may cancel the batch before offering a file, or cancel the
    // next item while its offer is still queued locally.
    for (batch_id, item_id, by_batch) in [("d1", "d2", true), ("d3", "d4", false)] {
        let item = file(item_id, "cancelled.pdf");
        let batch_id = batch_id.repeat(16);
        approve_batch(p, receiver, &batch_id, json!([item])).await;
        let target = if by_batch {
            json!(batch_id)
        } else {
            item["id"].clone()
        };
        let cancel = json!({"v":3,"id":target,"op":"file.cancel"});
        assert_eq!(request(p, cancel.clone()).await["state"], "cancelled");
        assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="cancelled"));
        assert_eq!(request(p, cancel).await["state"], "cancelled");
        assert_eq!(submit(item).await["error"], "conflict");
    }
    // Abort a live stream after the receiver has written data. The control
    // channel must still serve status and the next offer on either carrier.
    let id = "ab".repeat(16);
    let offer = json!({"v":3,"id":id,"op":"file.offer","kind":"pdf",
        "size":131072,"name":"partial.pdf","sha256":"a".repeat(64)});
    let (answer, ()) = tokio::join!(request(p, offer), async {
        let Update::Offer(o) = next(receiver).await else {
            panic!("missing partial offer")
        };
        receiver.command(Command::Accept(o.id.clone())).unwrap();
        receiver.command(Command::Reject(o.id)).unwrap();
    });
    assert_eq!(answer["ok"], true);
    let mut pipe = p.open_pipe(&format!("mercury.file.v3/{id}")).await.unwrap();
    assert!(matches!(receiver.next().await, Some(Update::OpeningPipe {id: key}) if key == id));
    assert!(
        matches!(receiver.next().await, Some(Update::Streaming {id: key, offset: 0}) if key == id)
    );
    let mut prefix = vec![b' '; 65536];
    prefix[..9].copy_from_slice(b"%PDF-1.7\n");
    pipe.write_all(&prefix).await.unwrap();
    assert!(matches!(receiver.next().await, Some(Update::Progress {bytes, ..}) if bytes>0));
    receiver.command(Command::Cancel).unwrap();
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="cancelled"));
    // Simulate bytes already in flight when cancellation won. They cannot
    // cause a pipe reset that discards the reverse receipt before it is read.
    pipe.write_all(&prefix[..8192]).await.unwrap();
    let mut receipt = Vec::new();
    while let Some(chunk) = pipe.read_chunk().await.unwrap() {
        receipt.extend(chunk);
        assert!(receipt.len() <= 512);
    }
    drop(pipe);
    let status = request(p, json!({"v":3,"id":id,"op":"file.status"})).await;
    assert_eq!(status["state"], "cancelled");
    assert_eq!(serde_json::from_slice::<Value>(&receipt).unwrap(), status);
    assert_eq!(fs::read_dir(inbox).unwrap().count(), before);
    for (idx, (bad, expected)) in [
        (&b"not a book"[..], "unsupported_file_type"),
        (&b"wrong digest"[..], "hash"),
        (&b"short"[..], "length"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("{:032x}", idx + 1);
        let hash = if idx == 1 {
            "f".repeat(64)
        } else {
            hex::encode(Sha256::digest(bad))
        };
        let offer = json!({"v":3,"id":id,"op":"file.offer","kind":"pdf","size":bad.len()+usize::from(idx==2),"name":"innocent.pdf","sha256":hash});
        let (answer, ()) = tokio::join!(request(p, offer.clone()), async {
            let Update::Offer(o) = next(receiver).await else {
                panic!("duplicate text or missing offer")
            };
            assert_eq!(request(p, offer.clone()).await["error"], "busy");
            receiver.command(Command::Accept(o.id)).unwrap();
        });
        assert_eq!(answer["ok"], true);
        let mut pipe = p.open_pipe(&format!("mercury.file.v3/{id}")).await.unwrap();
        pipe.write_all(bad).await.unwrap();
        pipe.finish().await.unwrap();
        let mut receipt = vec![];
        while let Some(chunk) = pipe.read_chunk().await.unwrap() {
            receipt.extend(chunk);
            assert!(receipt.len() <= 512);
        }
        let v = request(p, json!({"v":3,"id":id,"op":"file.status"})).await;
        assert_eq!(serde_json::from_slice::<Value>(&receipt).unwrap(), v);
        assert_eq!(v["state"], "failed");
        assert_eq!(v["error"], expected);
        assert!(matches!(next(receiver).await,Update::TransferError(e) if e==expected));
        assert_eq!(request(p, offer).await["error"], "conflict");
    }
    assert_eq!(fs::read_dir(inbox).unwrap().count(), before);
    for (name, reason) in [
        ("../x.pdf", "unsafe_name"),
        ("exploit.sh.pdf", "unsupported_file_type"),
    ] {
        let offer = json!({"v":3,"id":"e".repeat(32),"op":"file.offer","kind":"pdf","size":1,"name":name,"sha256":"1".repeat(64)});
        assert_eq!(request(p, offer).await["error"], reason);
    }

    // Cancel from the receiving UI after one real save. The previous item's
    // publication must neither mask cancellation nor lose its saved receipt.
    let batch_id = "b1".repeat(16);
    let first_id = "b2".repeat(16);
    let pdf = include_bytes!("../../protocol/book-v1/pdf.bin");
    let first = json!({"id":first_id,"name":"saved.pdf","kind":"pdf","size":pdf.len(),
        "sha256":hex::encode(Sha256::digest(pdf))});
    let second = file("b3", "unsent.pdf");
    approve_batch(p, receiver, &batch_id, json!([first, second])).await;
    assert_eq!(submit(first).await["ok"], true);
    assert!(matches!(next(receiver).await, Update::Receiving(_)));
    let mut pipe = p
        .open_pipe(&format!("mercury.file.v3/{first_id}"))
        .await
        .unwrap();
    pipe.write_all(pdf).await.unwrap();
    pipe.finish().await.unwrap();
    let mut receipt = Vec::new();
    while let Some(chunk) = pipe.read_chunk().await.unwrap() {
        receipt.extend(chunk);
    }
    assert!(matches!(next(receiver).await, Update::Saved(_)));
    receiver.command(Command::Cancel).unwrap();
    assert!(matches!(next(receiver).await, Update::TransferError(e) if e=="cancelled"));
    let status = |id: String| request(p, json!({"v":3,"op":"file.status","id":id}));
    assert_eq!(status(batch_id).await["state"], "cancelled");
    assert_eq!(
        status(first_id).await,
        serde_json::from_slice::<Value>(&receipt).unwrap()
    );
    assert_eq!(submit(second).await["error"], "conflict");
}

async fn approve_batch(p: &ConnectedPeer, receiver: &mut Session, id: &str, manifest: Value) {
    let batch = json!({"v":3,"op":"batch.offer","id":id,"manifest":manifest.to_string()});
    let (reply, ()) = tokio::join!(request(p, batch), async {
        let Update::BatchOffer { summary, .. } = next(receiver).await else {
            panic!("missing batch")
        };
        assert_eq!(summary.id, id);
        receiver.command(Command::Accept(summary.id)).unwrap();
    });
    assert_eq!(reply["ok"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nearby_reciprocal_hello_and_files() {
    // Exercise both initiator roles. These are Rust protocol endpoints with
    // different platform policies, independent of the platform radio drivers.
    for (quic, client, server) in [
        (false, "kindle", "windows"),
        (true, "windows", "kindle"),
        (true, "kindle", "android"),
        (false, "android", "kindle"),
        (true, "android", "windows"),
        (false, "windows", "android"),
        (false, "windows", "windows"),
        (true, "android", "android"),
    ] {
        timeout(
            Duration::from_secs(45),
            run_scenario(quic, client, server, "auto", false),
        )
        .await
        .unwrap();
    }
}

async fn scenario(quic: bool, client: &str, network: &str) {
    run_scenario(quic, client, "windows", network, false).await
}

// This test is opt-in because it exercises real payloads and requires several GiB of disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn kindle_size_boundaries() {
    timeout(
        Duration::from_secs(900),
        run_scenario(false, "kindle", "windows", "auto", true),
    )
    .await
    .unwrap();
}

async fn large_payloads(root: &Path, left: &mut Session, right: &mut Session) {
    use std::io::{Read, Write};
    let base = include_bytes!("../../protocol/book-v1/pdf.bin");
    let insert = base.windows(9).position(|w| w == b"startxref").unwrap();
    let path = root.join("large.pdf");
    let limit = demo_core::book::KINDLE_LIMIT;
    for size in [150 << 20, limit - 1, limit, limit + 1] {
        let mut writer = fs::File::create(&path).unwrap();
        writer.write_all(&base[..insert]).unwrap();
        let pad = [b'\n'; 65536];
        let mut n = size - base.len() as u64;
        while n > 0 {
            let take = n.min(pad.len() as u64);
            writer.write_all(&pad[..take as usize]).unwrap();
            n -= take;
        }
        writer.write_all(&base[insert..]).unwrap();
        drop(writer);
        for direction in 0..2 {
            let (sender, receiver) = if direction == 0 {
                (&mut *left, &mut *right)
            } else {
                (&mut *right, &mut *left)
            };
            sender.command(Command::File(path.clone())).unwrap();
            let event = if size > limit {
                next(sender).await
            } else {
                next(receiver).await
            };
            if size > limit {
                assert!(
                    matches!(event, Update::TransferError(ref e) if e == "too_large"),
                    "{event:?}"
                );
                continue;
            }
            let Update::Offer(offer) = event else {
                panic!("bad offer {event:?}")
            };
            assert_eq!(offer.size, size);
            receiver.command(Command::Accept(offer.id)).unwrap();
            let event = next(receiver).await;
            let Update::Saved(dest) = event else {
                panic!("bad result {event:?}")
            };
            assert_eq!(fs::metadata(&dest).unwrap().len(), size);
            let mut hash = Sha256::new();
            let mut file = fs::File::open(&dest).unwrap();
            let mut buffer = vec![0; 65536];
            loop {
                let n = file.read(&mut buffer).unwrap();
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
            assert_eq!(hex::encode(hash.finalize()), offer.sha256);
            assert!(matches!(next(sender).await, Update::Sent(_)));
            fs::remove_file(dest).unwrap();
        }
        println!("Checked {size} bytes in both directions");
    }
}
async fn run_scenario(quic: bool, client: &str, server: &str, network: &str, large: bool) {
    let reader = client == "kindle" || server == "kindle";
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let a = PeerRuntime::open(root.join("a")).unwrap();
    let b = PeerRuntime::open(root.join("b")).unwrap();
    let addr = "127.0.0.1:0".parse().unwrap();
    let mut host = b.host_quic(addr).await.unwrap();
    let invite = host.open_invitation().unwrap();
    let enrolled = a
        .client()
        .pair(host.local_addr(), invite.code())
        .await
        .unwrap();
    let accepted = host.accept().await.unwrap();
    enrolled.close();
    tokio::join!(enrolled.wait_closed(), accepted.wait_closed());
    let policy = if quic {
        TransportPolicy::QuicOnly
    } else {
        TransportPolicy::TcpOnly
    };
    let local = a
        .client()
        .connect_with_policy(host.local_addr(), b.peer_id(), policy)
        .await
        .unwrap();
    let remote = host.accept().await.unwrap();
    assert_eq!(
        local.control_route().carrier,
        if quic { Carrier::Quic } else { Carrier::Tcp }
    );
    let config = |central: bool| Config {
        platform: if central { client } else { server }.into(),
        network: network.into(),
        central,
        nonce: [1, 2, 3, 4],
        remote: (central && network != "auto").then(|| server.into()),
        inbox: root.join(if central { "left" } else { "right" }),
        kindle: if central { client } else { server } == "kindle",
        disrupted: false,
    };
    let (left, right) = tokio::join!(
        Session::start(local.clone(), config(true)),
        Session::start(remote, config(false))
    );
    let (mut left, mut right) = (left.unwrap(), right.unwrap());
    assert_eq!(right.remote(), client);
    assert_eq!(left.remote(), server);
    if large {
        large_payloads(root, &mut left, &mut right).await;
        tokio::join!(left.shutdown(), right.shutdown());
        return;
    }
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../protocol/book-v1");
    for k in ["pdf", "epub", "mobi", "azw3"] {
        if reader && k == "epub" {
            continue;
        }
        let path = root.join(format!("世界.{k}"));
        fs::copy(samples.join(format!("{k}.bin")), &path).unwrap();
        transfer(&mut left, &mut right, &path).await;
        transfer(&mut right, &mut left, &path).await;
    }
    let pdf = root.join("世界.pdf");
    if reader {
        let checked = demo_core::book::PreparedKindle::new(
            "prepared.pdf",
            fs::File::open(&pdf).unwrap(),
            || false,
        )
        .unwrap();
        let (kindle, recipient) = if client == "kindle" {
            (&mut left, &mut right)
        } else {
            (&mut right, &mut left)
        };
        transfer_command(kindle, recipient, &pdf, Command::PreparedKindle(checked)).await;
    }
    // The same three paths exercise both transport roles and the exact
    // per-file receipt barrier with a single user decision.
    for allow in [false, true] {
        let paths: Vec<_> = ["pdf", "mobi", "azw3"]
            .iter()
            .map(|k| root.join(format!("世界.{k}")))
            .collect();
        left.command(Command::Batch(paths.clone())).unwrap();
        let Update::BatchOffer { summary, names } = next(&mut right).await else {
            panic!("missing manifest")
        };
        assert_eq!(summary.kind, "batch");
        assert_eq!(names, ["世界.pdf", "世界.mobi", "世界.azw3"]);
        assert!(matches!(
            left.next().await,
            Some(Update::WaitingForBatch { count: 3, size }) if size == summary.size
        ));
        assert_eq!(
            summary.size,
            paths
                .iter()
                .map(|p| p.metadata().unwrap().len())
                .sum::<u64>()
        );
        if !allow {
            right.command(Command::Reject(summary.id)).unwrap();
            for side in [&mut left, &mut right] {
                assert!(
                    matches!(side.next().await,Some(Update::TransferError(e)) if e=="rejected")
                );
            }
            assert!(!root.join("right").join("世界 (1).pdf").exists());
            continue;
        }
        right.command(Command::Accept(summary.id)).unwrap();
        assert!(matches!(left.next().await, Some(Update::BatchApproved)));
        for path in paths {
            assert!(matches!(next(&mut right).await, Update::Receiving(_)));
            let Update::Saved(saved) = next(&mut right).await else {
                panic!("missing receipt")
            };
            assert_eq!(fs::read(saved).unwrap(), fs::read(&path).unwrap());
            assert!(
                matches!(next(&mut left).await,Update::Sent(name) if name == path.file_name().unwrap().to_str().unwrap())
            );
        }
    }
    let mut data = fs::read(&pdf).unwrap();
    let at = data.windows(9).position(|w| w == b"startxref").unwrap();
    data.splice(at..at, std::iter::repeat_n(b'\n', 65537 - data.len()));
    fs::write(&pdf, data).unwrap();
    transfer(&mut left, &mut right, &pdf).await;
    transfer(&mut right, &mut left, &pdf).await;
    for dir in ["left", "right"] {
        assert!(root.join(dir).join("世界 (1).pdf").exists());
        assert_eq!(
            fs::read(root.join(dir).join("世界.pdf")).unwrap(),
            fs::read(samples.join("pdf.bin")).unwrap()
        );
    }
    for cancel in [false, true] {
        left.command(Command::File(pdf.clone())).unwrap();
        let Update::Offer(o) = next(&mut right).await else {
            panic!()
        };
        if cancel {
            left.command(Command::Cancel).unwrap();
        } else {
            right.command(Command::Reject(o.id)).unwrap();
        }
        let expected = if cancel { "cancelled" } else { "rejected" };
        let err = next(&mut left).await;
        assert!(
            matches!(&err,Update::TransferError(e) if e==expected),
            "{err:?}"
        );
        assert!(matches!(next(&mut right).await,Update::TransferError(e) if e==expected));
    }
    if reader {
        fs::write(&pdf, "#!/bin/sh").unwrap();
        left.command(Command::File(pdf)).unwrap();
        assert!(
            matches!(next(&mut left).await,Update::TransferError(e) if e=="unsupported_file_type")
        );
        hostile(&local, &mut right, &root.join("right")).await;
    } else {
        for name in ["README", "sample.zip", "empty.dat"] {
            let p = root.join(name);
            fs::write(
                &p,
                if name == "empty.dat" {
                    &b""[..]
                } else {
                    &b"example"[..]
                },
            )
            .unwrap();
            transfer(&mut left, &mut right, &p).await;
            transfer(&mut right, &mut left, &p).await;
        }
        // A slow UI may be flushing history while a batch of tiny files
        // finishes. The receiving actor must keep sending real receipts.
        let paths = vec![root.join("empty.dat"); 12];
        left.command(Command::Batch(paths.clone())).unwrap();
        let Update::BatchOffer { summary, .. } = next(&mut right).await else {
            panic!("missing small-file batch")
        };
        right.command(Command::Accept(summary.id)).unwrap();
        for _ in &paths {
            let update = next(&mut left).await;
            assert!(matches!(update, Update::Sent(_)), "{update:?}");
        }
        for _ in &paths {
            assert!(matches!(next(&mut right).await, Update::Receiving(_)));
            assert!(matches!(next(&mut right).await, Update::Saved(_)));
        }
    }
    tokio::join!(left.shutdown(), right.shutdown());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tcp_two_instances() {
    timeout(Duration::from_secs(60), scenario(false, "kindle", "lan"))
        .await
        .unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quic_two_instances() {
    timeout(Duration::from_secs(60), scenario(true, "kindle", "lan"))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn windows_to_windows_authenticated_demo_sessions() {
    // Exercise the application protocol on loopback, without assuming two radios.
    for network in ["lan", "p2p"] {
        timeout(Duration::from_secs(60), scenario(true, "windows", network))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fragmented_receipt_requires_fin_and_no_status_round_trip() {
    receipt_scenario(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancellation_without_a_reply_after_fin_leaves_delivery_unconfirmed() {
    receipt_scenario(true).await;
}

async fn receipt_scenario(cancel_after_fin: bool) {
    let dir = tempfile::tempdir().unwrap();
    let a = PeerRuntime::open(dir.path().join("a")).unwrap();
    let b = PeerRuntime::open(dir.path().join("b")).unwrap();
    let mut host = b.host_quic("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let invite = host.open_invitation().unwrap();
    let local = a
        .client()
        .pair(host.local_addr(), invite.code())
        .await
        .unwrap();
    let remote = host.accept().await.unwrap();
    let config = Config {
        platform: "windows".into(),
        network: "lan".into(),
        central: true,
        nonce: [1, 2, 3, 4],
        remote: Some("windows".into()),
        inbox: dir.path().join("inbox"),
        kindle: false,
        disrupted: false,
    };
    let path = dir.path().join("note.txt");
    fs::write(&path, b"hello").unwrap();
    timeout(Duration::from_secs(5), async {
        let (session, ()) = tokio::join!(Session::start(local, config), async {
            let Some(Event::Call(call)) = remote.next_event().await else { panic!("missing hello") };
            let hello: Value = serde_json::from_slice(call.payload()).unwrap();
            assert_eq!(hello["v"], 3);
            call.reply(json!({"v":3,"ok":true,"platform":"windows","network":"lan"}).to_string().into_bytes()).await.unwrap();
        });
        let mut sender = session.unwrap();
        sender.command(Command::File(path)).unwrap();
        let Some(Event::Call(call)) = remote.next_event().await else { panic!("missing offer") };
        let offer: Value = serde_json::from_slice(call.payload()).unwrap();
        let id = offer["id"].as_str().unwrap();
        call.reply(json!({"v":3,"ok":true,"id":id}).to_string().into_bytes()).await.unwrap();
        let Some(Event::Pipe(incoming)) = remote.next_event().await else { panic!("missing data pipe") };
        assert_eq!(incoming.name(), format!("mercury.file.v3/{id}"));
        let mut pipe = incoming.accept().await.unwrap();
        let mut data = vec![];
        while let Some(chunk) = pipe.read_chunk().await.unwrap() {
            data.extend(chunk);
        }
        assert_eq!(data, b"hello");
        if cancel_after_fin {
            while !matches!(sender.next().await.unwrap(), Update::AwaitingReceipt { .. }) {}
            sender.command(Command::Cancel).unwrap();
            let Some(Event::Call(cancel)) = remote.next_event().await else { panic!("missing cancel") };
            let payload: Value = serde_json::from_slice(cancel.payload()).unwrap();
            assert_eq!(payload["op"], "file.cancel");
            assert_eq!(payload["id"], id);
            remote.close();
            let outcome = next(&mut sender).await;
            assert!(matches!(&outcome, Update::TransferError(e) if e == "outcome_unknown"), "{outcome:?}");
            sender.shutdown().await;
            return;
        }
        let receipt = json!({"v":3,"ok":true,"id":id,"state":"saved","size":5,"sha256":offer["sha256"]}).to_string();
        for chunk in receipt.as_bytes().chunks(7) {
            pipe.write_all(chunk).await.unwrap();
        }
        assert!(timeout(Duration::from_millis(50), next(&mut sender)).await.is_err());
        pipe.finish().await.unwrap();
        tokio::select! {
            _ = remote.next_event() => panic!("unexpected control request after receipt"),
            event = next(&mut sender) => assert!(matches!(event, Update::Sent(name) if name == "note.txt")),
        }
        sender.shutdown().await;
    }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn external_publication_is_the_protocol_receipt_barrier() {
    use demo_core::{Offer, PendingPublication, Publication, ReceiveDestination};
    use std::sync::{Arc, Mutex, mpsc};

    struct Destination {
        ready: tokio::sync::mpsc::UnboundedSender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl ReceiveDestination for Destination {
        fn check_space(&self, _: u64) -> Result<(), &'static str> {
            Ok(())
        }

        fn prepare(
            &self,
            source: &Path,
            offer: &Offer,
            cancelled: &dyn Fn() -> bool,
        ) -> Result<Box<dyn PendingPublication>, &'static str> {
            assert_eq!(fs::read(source).unwrap(), b"hello");
            self.ready.send(()).unwrap();
            while !cancelled() {
                match self
                    .release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_millis(20))
                {
                    Ok(()) => return Ok(Box::new(Receipt(offer.size))),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Err("io"),
                }
            }
            Err("cancelled")
        }
    }

    struct Receipt(u64);
    impl PendingPublication for Receipt {
        fn commit(&mut self) -> Result<Publication, &'static str> {
            Ok(Publication {
                name: "note (1).txt".into(),
                size: self.0,
                uri: "content://media/external_primary/downloads/42".into(),
            })
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let a = PeerRuntime::open(root.join("a")).unwrap();
    let b = PeerRuntime::open(root.join("b")).unwrap();
    let mut host = b.host_quic("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let invite = host.open_invitation().unwrap();
    let local = a
        .client()
        .pair(host.local_addr(), invite.code())
        .await
        .unwrap();
    let remote = host.accept().await.unwrap();
    let config = |central: bool| Config {
        platform: if central { "windows" } else { "android" }.into(),
        network: "auto".into(),
        central,
        nonce: [0; 4],
        remote: None,
        inbox: root.join(if central { "left" } else { "right" }),
        kindle: false,
        disrupted: false,
    };
    let (ready, mut prepared) = tokio::sync::mpsc::unbounded_channel();
    let (release, completion) = mpsc::channel();
    let destination = Arc::new(Destination {
        ready,
        release: Mutex::new(completion),
    });
    let (sender, receiver) = tokio::join!(
        Session::start(local.clone(), config(true)),
        Session::start_with_destination(remote, config(false), destination),
    );
    let (mut sender, mut receiver) = (sender.unwrap(), receiver.unwrap());
    let path = root.join("note.txt");
    fs::write(&path, b"hello").unwrap();
    for cancel in [false, true] {
        sender.command(Command::File(path.clone())).unwrap();
        let Update::Offer(offer) = next(&mut receiver).await else {
            panic!("missing offer")
        };
        receiver.command(Command::Accept(offer.id.clone())).unwrap();
        timeout(Duration::from_secs(8), prepared.recv())
            .await
            .unwrap()
            .unwrap();
        let status = request(&local, json!({"v":3,"op":"file.status","id":offer.id})).await;
        assert_eq!(status["state"], "verifying");
        // Neither side may derive completion or its phase from byte counts.
        for (side, sending) in [(&mut sender, true), (&mut receiver, false)] {
            if sending {
                assert!(matches!(side.next().await, Some(Update::Waiting)));
            }
            assert!(matches!(side.next().await, Some(Update::OpeningPipe {id}) if id == offer.id));
            assert!(
                matches!(side.next().await, Some(Update::Streaming {id, offset:0}) if id == offer.id)
            );
            loop {
                match timeout(Duration::from_secs(2), side.next()).await.unwrap() {
                    Some(Update::Waiting | Update::Progress { .. }) => continue,
                    Some(Update::AwaitingReceipt { id }) if sending => assert_eq!(id, offer.id),
                    Some(Update::Verifying { id }) if !sending => assert_eq!(id, offer.id),
                    other => panic!("unexpected update while publication blocked: {other:?}"),
                }
                break;
            }
        }
        assert!(
            timeout(Duration::from_millis(80), next(&mut sender))
                .await
                .is_err()
        );
        if cancel {
            receiver.command(Command::Cancel).unwrap();
            assert!(
                matches!(next(&mut receiver).await, Update::TransferError(e) if e=="cancelled")
            );
            assert!(matches!(next(&mut sender).await, Update::TransferError(e) if e=="cancelled"));
        } else {
            release.send(()).unwrap();
            assert!(
                matches!(next(&mut receiver).await, Update::Published(p) if p.name=="note (1).txt" && p.size==5)
            );
            assert!(matches!(next(&mut sender).await, Update::Sent(name) if name=="note.txt"));
            sender.command(Command::Cancel).unwrap();
            receiver.command(Command::Cancel).unwrap();
        }
        assert_eq!(fs::read_dir(root.join("right")).unwrap().count(), 0);
    }
    tokio::join!(sender.shutdown(), receiver.shutdown());
}
