use mercury_core::{Config, ForgetQueue, Session};
use peer_runtime::{Event, PeerRuntime, TransportPolicy};
use serde_json::{Value, json};
use std::path::Path;

fn config(root: &Path, phone: bool) -> Config {
    Config {
        platform: if phone { "android" } else { "kindle" }.into(),
        network: "auto".into(),
        central: phone,
        nonce: [0; 4],
        remote: None,
        inbox: root.join("inbox"),
        kindle: !phone,
        disrupted: false,
    }
}

#[tokio::test]
async fn authenticated_removal_survives_restart_and_allows_fresh_pairing() {
    for (left, right) in [(true, false), (false, true), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        let phone = PeerRuntime::open(a.join("peer")).unwrap();
        let reader = PeerRuntime::open(b.join("peer")).unwrap();
        let mut host = reader
            .host_quic("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let invitation = host.open_invitation().unwrap();
        let enrolled = phone
            .client()
            .pair(host.local_addr(), invitation.code())
            .await
            .unwrap();
        let accepted = host.accept().await.unwrap();
        enrolled.close();
        tokio::join!(enrolled.wait_closed(), accepted.wait_closed());

        for (root, peer, initiate) in [(&a, reader.peer_id(), left), (&b, phone.peer_id(), right)] {
            if initiate {
                let queue = ForgetQueue::open(root).unwrap();
                queue.request(peer).unwrap();
                assert!(queue.claim(peer));
                assert!(!queue.claim(peer));
                assert!(queue.confirmed().is_empty());
            }
        }
        assert!(phone.is_pinned(reader.peer_id()) && reader.is_pinned(phone.peer_id()));
        let qa = ForgetQueue::open(&a).unwrap();
        let qb = ForgetQueue::open(&b).unwrap();
        assert_eq!(qa.pending(reader.peer_id()), left);
        assert_eq!(qb.pending(phone.peer_id()), right);
        let first = phone
            .client()
            .connect_with_policy(
                host.local_addr(),
                reader.peer_id(),
                TransportPolicy::TcpOnly,
            )
            .await
            .unwrap();
        let second = host.accept().await.unwrap();
        let (one, two) = tokio::join!(
            Session::start_managed(first.clone(), config(&a, true), None, None, &qa),
            Session::start_managed(second.clone(), config(&b, false), None, None, &qb)
        );
        assert!(one.unwrap().is_none() && two.unwrap().is_none());
        for (root, runtime, peer) in [
            (&a, &phone, reader.peer_id()),
            (&b, &reader, phone.peer_id()),
        ] {
            let queue = ForgetQueue::open(root).unwrap();
            assert_eq!(queue.confirmed(), vec![peer]);
            assert!(runtime.revoke(peer).await.unwrap());
            queue.finish(peer).unwrap();
            assert!(!ForgetQueue::open(root).unwrap().pending(peer));
            assert!(!runtime.is_pinned(peer));
        }
        drop(host);
        let mut host = reader
            .host_quic("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let invitation = host.open_invitation().unwrap();
        let new_peer = phone
            .client()
            .pair(host.local_addr(), invitation.code())
            .await
            .unwrap();
        let other = host.accept().await.unwrap();
        assert_eq!(new_peer.peer_id(), reader.peer_id());
        assert_eq!(other.peer_id(), phone.peer_id());
        let qa = ForgetQueue::open(&a).unwrap();
        let qb = ForgetQueue::open(&b).unwrap();
        let (one, two) = tokio::join!(
            Session::start_managed(new_peer, config(&a, true), None, None, &qa),
            Session::start_managed(other, config(&b, false), None, None, &qb)
        );
        assert!(one.unwrap().is_some() && two.unwrap().is_some());
    }
}

#[tokio::test]
async fn disconnect_before_receipt_preserves_pin_and_pending_request() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = PeerRuntime::open(root.join("a")).unwrap();
    let b = PeerRuntime::open(root.join("b")).unwrap();
    let mut host = b.host_quic("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let invitation = host.open_invitation().unwrap();
    let local = a
        .client()
        .pair(host.local_addr(), invitation.code())
        .await
        .unwrap();
    let other = host.accept().await.unwrap();
    let queue = ForgetQueue::open(root).unwrap();
    queue.request(b.peer_id()).unwrap();
    let (result, ()) = tokio::join!(
        Session::start_managed(local, config(root, true), None, None, &queue),
        async {
            let Some(Event::Call(call)) = other.next_event().await else {
                panic!("missing request")
            };
            let v: serde_json::Value = serde_json::from_slice(call.payload()).unwrap();
            assert_eq!(v["op"], "mercury.forget");
            other.close();
        }
    );
    assert!(result.is_err());
    assert!(a.is_pinned(b.peer_id()) && b.is_pinned(a.peer_id()));
    assert!(queue.confirmed().is_empty() && queue.pending(b.peer_id()));
}

#[tokio::test]
async fn generic_hello_or_wrong_commit_cannot_remove_a_pair() {
    for wrong_commit in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = PeerRuntime::open(root.join("a")).unwrap();
        let b = PeerRuntime::open(root.join("b")).unwrap();
        let mut host = b.host_quic("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let invite = host.open_invitation().unwrap();
        let local = a
            .client()
            .pair(host.local_addr(), invite.code())
            .await
            .unwrap();
        let other = host.accept().await.unwrap();
        let queue = ForgetQueue::open(root).unwrap();
        queue.request(b.peer_id()).unwrap();
        let result = tokio::join!(
            Session::start_managed(local, config(root, true), None, None, &queue),
            async {
                let Some(Event::Call(call)) = other.next_event().await else {
                    panic!()
                };
                let request: Value = serde_json::from_slice(call.payload()).unwrap();
                let hello =
                    json!({"v":3,"op":"mercury.hello","platform":"kindle","network":"auto"});
                other.call(hello.to_string().into_bytes()).await.unwrap();
                let mut reply = json!({"v":3,"ok":true,"platform":"kindle","network":"auto"});
                if wrong_commit {
                    reply["id"] = request["id"].clone();
                }
                call.reply(reply.to_string().into_bytes()).await.unwrap();
                if wrong_commit {
                    let Some(Event::Call(commit)) = other.next_event().await else {
                        panic!()
                    };
                    let ack = json!({"v":3,"ok":true,"id":request["id"]});
                    commit.reply(ack.to_string().into_bytes()).await.unwrap();
                    let bad = json!({"v":3,"op":"mercury.forget.commit","id":"ab".repeat(16)});
                    let _ = other.call(bad.to_string().into_bytes()).await;
                }
            }
        );
        assert!(result.0.is_err());
        assert!(a.is_pinned(b.peer_id()) && b.is_pinned(a.peer_id()));
        assert!(queue.pending(b.peer_id()) && queue.confirmed().is_empty());
    }
}
