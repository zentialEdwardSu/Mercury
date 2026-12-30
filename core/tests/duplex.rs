use mercury_core::{
    ClientMode, Command, Config, ForgetQueue, PreparingBatch, Recovery, Session, Update,
};
use peer_runtime::{ConnectedPeer, Event, PeerRuntime};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};
use tokio::time::timeout;
fn config(root: &Path, pc: bool) -> Config {
    Config {
        platform: if pc { "windows" } else { "android" }.into(),
        central: pc,
        network: "auto".into(),
        remote: None,
        kindle: false,
        inbox: root.join(if pc { "a-in" } else { "b-in" }),
        nonce: [0; 4],
        disrupted: false,
    }
}
async fn pair(root: &Path) -> (PeerRuntime, PeerRuntime, ConnectedPeer, ConnectedPeer) {
    let pc = PeerRuntime::open(root.join("a")).unwrap();
    let mobile = PeerRuntime::open(root.join("b")).unwrap();
    let mut host = mobile
        .host_quic("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let invitation = host.open_invitation().unwrap();
    let local = pc
        .client()
        .pair(host.local_addr(), invitation.code())
        .await
        .unwrap();
    let remote = host.accept().await.unwrap();
    (pc, mobile, local, remote)
}
async fn sessions(root: &Path, temporary: bool) -> (Session, Session, Session, Session) {
    let (pc, mobile, local, remote) = pair(root).await;
    // Both clients retire the pairing connection. The first transfer (or
    // invitation) must work over a fresh link using the saved identities.
    tokio::try_join!(
        finish_pairing(root, local.clone(), true),
        finish_pairing(root, remote.clone(), false)
    )
    .unwrap();
    tokio::join!(local.wait_closed(), remote.wait_closed());
    let mut host = mobile
        .host_quic("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let local = pc
        .client()
        .connect(host.local_addr(), mobile.peer_id())
        .await
        .unwrap();
    let remote = host.accept().await.unwrap();
    let q1 = ForgetQueue::open(&root.join("a")).unwrap();
    let q2 = ForgetQueue::open(&root.join("b")).unwrap();
    let mode = |invite| ClientMode {
        invite,
        pairing: false,
        confirm: Box::new(move || temporary),
    };
    let (a, b) = tokio::join!(
        Session::start_client(
            local,
            config(root, true),
            None,
            Recovery::default(),
            &q1,
            mode(temporary)
        ),
        Session::start_client(
            remote,
            config(root, false),
            None,
            Recovery::default(),
            &q2,
            mode(false)
        )
    );
    let (mut a, mut b) = (a.unwrap().unwrap(), b.unwrap().unwrap());
    assert_eq!(a.temporary(), temporary);
    assert_eq!(b.temporary(), temporary);
    let ar = a.take_receiver().unwrap();
    let br = b.take_receiver().unwrap();
    (a, ar, b, br)
}
async fn next(s: &mut Session) -> Update {
    timeout(Duration::from_secs(10), async {
        loop {
            let event = s.next().await.expect("live connection");
            if !event.is_activity() {
                return event;
            }
        }
    })
    .await
    .unwrap()
}

async fn finish_pairing(root: &Path, local: ConnectedPeer, pc: bool) -> std::io::Result<()> {
    let queue = ForgetQueue::open(&root.join(if pc { "a" } else { "b" }))?;
    let mode = ClientMode {
        invite: false,
        pairing: true,
        confirm: Box::new(|| panic!("unexpected invitation")),
    };
    let mut session = Session::start_client(
        local,
        config(root, pc),
        None,
        Recovery::default(),
        &queue,
        mode,
    )
    .await?
    .expect("no pending removal");
    assert_eq!(session.remote(), if pc { "android" } else { "windows" });
    session.take_receiver().unwrap().shutdown().await;
    session.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn pinned_device_distinguishes_disconnect_from_incompatible_or_malformed_reply() {
    use std::io::ErrorKind;
    for (reply, expected) in [
        (None, ErrorKind::ConnectionAborted),
        (
            Some(json!({"v":2,"ok":true,"platform":"android","network":"auto"})),
            ErrorKind::Unsupported,
        ),
        (Some(json!({"ok":true})), ErrorKind::InvalidData),
        (
            Some(json!({"v":3,"ok":false,"error":"rejected"})),
            ErrorKind::ConnectionRefused,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (pc, phone, local, remote) = pair(root).await;
        let (result, ()) = tokio::join!(finish_pairing(root, local, true), async {
            let Some(Event::Call(call)) = remote.next_event().await else {
                panic!("missing hello");
            };
            match reply {
                Some(v) => call.reply(v.to_string().into_bytes()).await.unwrap(),
                None => remote.close(),
            }
        });
        assert_eq!(result.unwrap_err().kind(), expected);
        assert!(pc.is_pinned(phone.peer_id()) && phone.is_pinned(pc.peer_id()));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pairing_close_delivers_the_last_hello_reply() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (pc, phone, local, remote) = pair(root).await;
    let delayed_peer = async {
        let Some(Event::Call(call)) = remote.next_event().await else {
            panic!("missing hello");
        };
        // Answer first so the PC has nothing left to wait for when it replies.
        let reply = json!({"v":3,"ok":true,"platform":"android","network":"auto"});
        call.reply(reply.to_string().into_bytes()).await.unwrap();
        let hello = json!({"v":3,"op":"mercury.hello","platform":"android","network":"auto"});
        let response = remote.call(hello.to_string().into_bytes()).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&response).unwrap(),
            json!({"v":3,"ok":true,"platform":"windows","network":"auto"})
        );
        let Some(Event::Notification(raw)) = remote.next_event().await else {
            panic!("pairing socket closed before the peer could confirm the reply");
        };
        assert_eq!(
            serde_json::from_slice::<Value>(&raw).unwrap(),
            json!({"v":3,"op":"idle"})
        );
        remote.notify(raw).await.unwrap();
    };
    timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(finish_pairing(root, local, true), delayed_peer);
        result.unwrap();
    })
    .await
    .unwrap();
    assert!(pc.is_pinned(phone.peer_id()) && phone.is_pinned(pc.peer_id()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn temporary_invitation_allows_independent_decisions_in_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut a, mut ar, mut b, mut br) = sessions(root, true).await;
    let one = root.join("x.txt");
    let two = root.join("y.txt");
    fs::write(&one, b"x").unwrap();
    fs::write(&two, b"y").unwrap();
    a.command(Command::File(one.clone())).unwrap();
    b.command(Command::File(two)).unwrap();
    let Update::Offer(x) = next(&mut br).await else {
        panic!()
    };
    let Update::Offer(y) = next(&mut ar).await else {
        panic!()
    };
    br.command(Command::Reject(x.id)).unwrap();
    ar.command(Command::Accept(y.id)).unwrap();
    for s in [&mut a, &mut br] {
        let u = next(s).await;
        assert!(
            matches!(&u,Update::TransferError(e) if e=="rejected"),
            "{u:?}"
        );
    }
    assert!(matches!(next(&mut ar).await, Update::Saved(_)));
    assert!(matches!(next(&mut b).await, Update::Sent(_)));
    assert!(!root.join("b-in/x.txt").exists());
    a.command(Command::File(one)).unwrap();
    let Update::Offer(x) = next(&mut br).await else {
        panic!()
    };
    br.command(Command::Accept(x.id)).unwrap();
    assert!(matches!(next(&mut br).await, Update::Saved(_)));
    assert!(matches!(next(&mut a).await, Update::Sent(_)));
    assert_eq!(fs::read(root.join("b-in/x.txt")).unwrap(), b"x");
    a.shutdown().await;
    assert!(matches!(next(&mut br).await, Update::Closed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn segmented_folder_manifest_restores_empty_paths_and_reserves_one_new_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut a, _ar, _b, mut br) = sessions(root, false).await;
    let path = root.join("original.txt");
    fs::write(&path, b"one").unwrap();
    let empty = root.join("empty");
    fs::create_dir(&empty).unwrap();
    fs::create_dir_all(root.join("b-in/Travel")).unwrap();
    let mut items: Vec<_> = (0..180)
        .map(|i| (path.clone(), format!("Travel/photos/photo-{i}.txt")))
        .collect();
    items.push((empty, "Travel/tickets/".into()));
    a.command(Command::Preparing(
        PreparingBatch::named(items, false),
        None,
    ))
    .unwrap();
    let Update::BatchOffer { summary, names, .. } = next(&mut br).await else {
        panic!()
    };
    assert_eq!(names.len(), 181);
    assert!(!root.join("b-in/Travel (1)").exists());
    br.command(Command::Accept(summary.id)).unwrap();
    for _ in 0..181 {
        assert!(matches!(next(&mut br).await, Update::Receiving(_)));
        let result = next(&mut br).await;
        assert!(matches!(&result, Update::Saved(_)), "{result:?}");
        assert!(matches!(next(&mut a).await, Update::Sent(_)));
    }
    assert_eq!(
        fs::read(root.join("b-in/Travel (1)/photos/photo-179.txt")).unwrap(),
        b"one"
    );
    assert!(root.join("b-in/Travel (1)/tickets").is_dir());
    assert_eq!(fs::read_dir(root.join("b-in/Travel")).unwrap().count(), 0);
    assert!(!root.join("b-in/Travel (2)").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paused_sender_does_not_stall_other_direction_or_survive_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut a, mut ar, mut b, mut br) = sessions(root, false).await;
    let large = root.join("large.bin");
    fs::File::create(&large)
        .unwrap()
        .set_len(32 * 1024 * 1024)
        .unwrap();
    let small = root.join("small.txt");
    fs::write(&small, b"independent").unwrap();
    a.command(Command::File(large)).unwrap();
    let Update::Offer(offer) = next(&mut br).await else {
        panic!()
    };
    br.command(Command::Accept(offer.id)).unwrap();
    timeout(Duration::from_secs(12), async {
        while !matches!(a.next().await.unwrap(), Update::Streaming { .. }) {}
    })
    .await
    .unwrap();
    a.command(Command::Pause(true)).unwrap();
    b.command(Command::File(small.clone())).unwrap();
    let Update::Offer(reverse) = next(&mut ar).await else {
        panic!()
    };
    ar.command(Command::Accept(reverse.id)).unwrap();
    assert!(matches!(next(&mut ar).await, Update::Saved(_)));
    assert!(matches!(next(&mut b).await, Update::Sent(_)));
    assert!(!root.join("b-in/large.bin").exists());
    br.command(Command::Cancel).unwrap();
    for s in [&mut br, &mut a] {
        let result = next(s).await;
        assert!(
            matches!(&result, Update::TransferError(e) if e=="cancelled"),
            "{result:?}"
        );
    }
    a.command(Command::File(small)).unwrap();
    let Update::Offer(offer) = next(&mut br).await else {
        panic!()
    };
    br.command(Command::Accept(offer.id)).unwrap();
    assert!(matches!(next(&mut br).await, Update::Saved(_)));
    assert!(matches!(next(&mut a).await, Update::Sent(_)));
}

#[tokio::test]
async fn malformed_notices_share_strikes_and_parts_cannot_replace_an_active_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (_pc, _phone, local, remote) = pair(root).await;
    let queue = ForgetQueue::open(&root.join("a")).unwrap();
    let mode = ClientMode {
        pairing: false,
        invite: false,
        confirm: Box::new(|| false),
    };
    let (session, ()) = tokio::join!(
        Session::start_client(
            local,
            config(root, true),
            None,
            Recovery::default(),
            &queue,
            mode
        ),
        async {
            let Some(Event::Call(call)) = remote.next_event().await else {
                panic!("missing hello")
            };
            let response = json!({"v":3,"ok":true,"platform":"android","network":"auto"});
            call.reply(response.to_string().into_bytes()).await.unwrap();
            let hello = json!({"v":3,"op":"mercury.hello","platform":"android","network":"auto"});
            remote.call(hello.to_string().into_bytes()).await.unwrap();
        }
    );
    let session = session.unwrap().unwrap();
    let part = |id: String, offset: u64| {
        let raw = json!({"v":3,"op":"batch.part","id":id,"offset":offset,"part":"x"});
        let remote = &remote;
        async move {
            let reply = timeout(
                Duration::from_secs(3),
                remote.call(raw.to_string().into_bytes()),
            )
            .await
            .unwrap()
            .unwrap();
            serde_json::from_slice::<Value>(&reply).unwrap()
        }
    };
    let id = "12".repeat(16);
    remote.notify(b"{".to_vec()).await.unwrap();
    assert_eq!(part(id.clone(), 0).await["ok"], true);
    assert_eq!(part("ab".repeat(16), 0).await["error"], "conflict");
    // Invalid sender-side notice followed by a third receiver-side violation.
    let pause = json!({"v":3,"op":"file.pause","id":id,"sender":false,"paused":"invalid"});
    remote.notify(pause.to_string().into_bytes()).await.unwrap();
    assert_eq!(part(id, 1).await["ok"], true);
    remote.notify(b"{".to_vec()).await.unwrap();
    timeout(Duration::from_secs(3), remote.wait_closed())
        .await
        .unwrap();
    session.shutdown().await;
}
