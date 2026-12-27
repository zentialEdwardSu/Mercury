use mercury_core::{
    ClientMode, Command, Config, ForgetQueue, PreparingBatch, Recovery, Session, Update,
};
use peer_runtime::PeerRuntime;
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
async fn sessions(root: &Path, temporary: bool) -> (Session, Session, Session, Session) {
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
    let q1 = ForgetQueue::open(&root.join("a")).unwrap();
    let q2 = ForgetQueue::open(&root.join("b")).unwrap();
    let mode = |invite| ClientMode {
        invite,
        ephemeral: false,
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
