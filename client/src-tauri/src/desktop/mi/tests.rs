use super::*;

fn device(port: u16) -> Device {
    Device {
        did: "0999AABB".into(),
        name: "Phone".into(),
        address: ([127, 0, 0, 1], port).into(),
        seen: Instant::now(),
    }
}

#[test]
fn signed_out_devices_are_distinct_from_pins_and_expire() {
    let tmp = tempfile::tempdir().unwrap();
    let mut m = Model::load(tmp.path()).unwrap();
    assert_eq!(m.snapshot()["miShare"], "off");
    m.set_mi_share(true).unwrap();
    let did = m.mi.identity;
    drop(m);
    let mut m = Model::load(tmp.path()).unwrap();
    assert!(m.mi.enabled);
    assert_eq!(did, m.mi.identity);
    m.peers = vec![json!({"name":"Phone","paired":true,"online":true,"id":"existing","auto":true})];
    assert!(m.mi.observe(device(32001)));
    assert!(!m.mi.observe(device(32001)));
    let snapshot = m.snapshot();
    assert_eq!(snapshot["peers"].as_array().unwrap().len(), 2);
    let row = &snapshot["peers"][1];
    assert_eq!(row["protocol"], "lyra");
    assert_eq!(row["auto"], false);
    assert_eq!(row["paired"], false);
    assert!(!snapshot.to_string().contains("127.0.0.1"));
    let key = row["id"].as_str().unwrap();
    assert!(m.reserve(key, false, false).is_err());
    assert!(m.reserve(key, false, true).is_err());
    assert!(m.mi.observe(device(32002)));
    assert!(m.mi.row(key).is_none());
    m.mi.devices.values_mut().next().unwrap().seen -= TTL;
    assert_eq!(m.snapshot()["peers"], json!(m.peers));
    m.set_mi_share(false).unwrap();
    assert!(m.mi.devices.is_empty());
    assert_eq!(m.snapshot()["miShare"], "off");
}

#[test]
fn stale_target_and_folder_cannot_start_a_transfer() {
    let tmp = tempfile::tempdir().unwrap();
    let mut m = Model::load(tmp.path()).unwrap();
    m.set_mi_share(true).unwrap();
    m.mi.observe(device(32001));
    let key = m.mi.devices.keys().next().unwrap().clone();
    let folder = tmp.path().join("sample");
    fs::create_dir(&folder).unwrap();
    m.add(vec![folder]).unwrap();
    assert_eq!(m.reserve(&key, true, false).unwrap_err(), "mi_files_only");
    m.draft.files.clear();
    m.add_content(&json!({"text":"hello"})).unwrap();
    m.reserve(&key, true, false).unwrap();
    assert!(m.request.is_none());
    assert_eq!(m.queue.len(), 1);
    assert!(m.set_mi_share(false).is_err());
    m.mi.observe(device(32002));
    let shared = Arc::new(Mutex::new(m));
    let mut m = shared.lock().unwrap();
    start_next(&shared, &mut m);
    assert!(m.queue.is_empty());
    assert!(!m.working());
    assert_eq!(m.draft.files.len(), 1);
    assert_eq!(m.error.as_deref(), Some("select_online"));
    assert!(m.draft.files[0].path.exists());
}

fn wait_for(ui: &Shared, check: impl Fn(&Model) -> bool) {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        {
            let mut m = ui.lock().unwrap();
            if check(&m) {
                return;
            }
            assert!(Instant::now() < until, "timed out: {}", m.snapshot());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

// The upstream entry point advertises an mDNS service. Only run explicitly,
// with a synthetic name and an inbound filter restricted to localhost.
#[test]
#[ignore = "uses local UDP, mDNS and TCP sockets"]
fn signed_out_loopback_approval_rejection_and_delivery() {
    let tmp = tempfile::tempdir().unwrap();
    let inbox = tmp.path().join("inbox");
    let source = tmp.path().join("source");
    fs::create_dir(&inbox).unwrap();
    fs::create_dir(&source).unwrap();
    let a = source.join("笔记.txt");
    let b = source.join("image.bin");
    let payload: Vec<_> = (0..250_000).map(|n| (n % 251) as u8).collect();
    fs::write(&a, "你好").unwrap();
    fs::write(&b, &payload).unwrap();
    fs::write(inbox.join("image.bin"), b"original").unwrap();

    let runtime = PeerRuntime::open(tmp.path().join("peer")).unwrap();
    let mut receiver = Model::load_named(tmp.path(), "Mercury fixture".into()).unwrap();
    receiver.set_mi_share(true).unwrap();
    let generation = receiver.mi.generation;
    let identity = receiver.mi.identity;
    let rx = Arc::new(Mutex::new(receiver));
    let handle = {
        let rx = rx.clone();
        let dir = inbox.clone();
        thread::spawn(move || {
            receive::serve(
                &rx,
                generation,
                "Mercury fixture",
                identity,
                dir,
                Some("127.0.0.1".parse().unwrap()),
            )
        })
    };
    wait_for(&rx, |m| m.mi.port.is_some());
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 1);
    let port = rx.lock().unwrap().mi.port.unwrap();
    let mut sender = Model::load_named(&source, "Sending fixture".into()).unwrap();
    sender.set_mi_share(true).unwrap();
    let discovered =
        native_send::discover_peers(sender.mi.identity, None, Duration::from_secs(3)).unwrap();
    assert!(
        discovered.iter().any(|p| p.did == identity.to_text()
            && p.port == port
            && p.device_type == Some(21)
            && !p.same_account),
        "signed-out Windows mDNS record missing"
    );
    sender.mi.observe(device(port));
    sender.add(vec![a.clone(), b.clone()]).unwrap();
    let key = sender.mi.devices.keys().next().unwrap().clone();
    let tx = Arc::new(Mutex::new(sender));

    for answer in ["no", "yes"] {
        {
            let mut m = tx.lock().unwrap();
            m.mi.observe(device(port));
            m.reserve(&key, true, false).unwrap();
            start_next(&tx, &mut m);
            assert!(!m.snapshot()["tasks"][0]["canPause"].as_bool().unwrap());
        }
        wait_for(&rx, |m| m.pending_prompt().is_some());
        {
            let mut m = rx.lock().unwrap();
            let p = m.pending_prompt().unwrap().clone();
            assert_eq!(p["protocol"], "lyra");
            assert_eq!(p["count"], 2);
            assert_eq!(p["size"], payload.len() + 6);
            assert!(!inbox.join("笔记.txt").exists());
            assert_eq!(fs::read_dir(&inbox).unwrap().count(), 1);
            assert!(
                m.act("respond", json!({"id":"stale","value":"yes"}), &runtime)
                    .is_err()
            );
            m.act("respond", json!({"id":p["id"],"value":answer}), &runtime)
                .unwrap();
        }
        wait_for(&tx, |m| !m.working());
        wait_for(&rx, |m| !m.working());
        if answer == "no" {
            assert_eq!(fs::read_dir(&inbox).unwrap().count(), 1);
            assert_eq!(tx.lock().unwrap().draft.files.len(), 2);
            assert!(!inbox.join("笔记.txt").exists());
            assert!(rx.lock().unwrap().completions.is_empty());
        }
    }
    // Cleanup must not wait for disabling Xiaomi Share or quitting Mercury.
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 3);
    rx.lock().unwrap().stopping = true;
    handle.join().unwrap().unwrap();
    assert_eq!(fs::read(inbox.join("image.bin")).unwrap(), b"original");
    assert_eq!(fs::read(inbox.join("image (1).bin")).unwrap(), payload);
    assert_eq!(
        fs::read(inbox.join("笔记.txt")).unwrap(),
        fs::read(&a).unwrap()
    );
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 3);
    for ui in [&tx, &rx] {
        let m = ui.lock().unwrap();
        assert_eq!(m.completions.len(), 1);
        assert_eq!(m.completions[0]["files"].as_array().unwrap().len(), 2);
    }
    assert!(tx.lock().unwrap().draft.files.is_empty());
    assert!(a.exists() && b.exists());
}
