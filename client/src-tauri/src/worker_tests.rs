use super::*;
use crate::host::outbox;
use mercury_core::{Offer, PendingPublication, Publication, ReceiveDestination};
use statig::prelude::*;
use std::{fs, path::Path, sync::Mutex};

fn sending(ui: &Shared, id: &str) -> Intent {
    Intent::Send(Preflight::start(&ui.lock().unwrap(), id))
}

#[test]
fn paired_name_ignores_missing_invalid_and_short_ble_names_and_preserves_policy() {
    let root = tempfile::tempdir().unwrap();
    let mut m = Model::load_named(root.path(), "PC".into()).unwrap();
    let id = hex::encode([3u8; 32]);
    m.update_pref(&id, |p| {
        p.platform = "android".into();
        p.automatic = true;
    })
    .unwrap();
    let full = "我的手机 Pro";
    assert_eq!(remember_name(&mut m, &id, Some(full), true), Some(full));
    let changes = m.db.read(|db| Ok(db.total_changes())).unwrap();
    for (name, lan) in [
        (None, true),
        (Some("  "), true),
        (Some("bad\u{202e}name"), true),
        (Some("我的手机"), false),
        (Some(full), true),
    ] {
        remember_name(&mut m, &id, name, lan);
    }
    assert_eq!(m.db.read(|db| Ok(db.total_changes())).unwrap(), changes);
    assert_eq!(m.preferences[&id].broadcast, full);

    // A complete LAN announcement can intentionally shorten the name.
    remember_name(&mut m, &id, Some("我的手机"), true);
    drop(m);
    let restored = Model::load_named(root.path(), "PC".into()).unwrap();
    let pref = &restored.preferences[&id];
    assert_eq!(pref.broadcast, "我的手机");
    assert_eq!(pref.platform, "android");
    assert!(pref.automatic);
}

#[test]
fn failed_name_write_keeps_the_last_commit_and_retries_on_rediscovery() {
    let root = tempfile::tempdir().unwrap();
    let mut m = Model::load_named(root.path(), "PC".into()).unwrap();
    let id = hex::encode([4u8; 32]);
    remember_name(&mut m, &id, Some("Phone"), false);
    m.db.read(|db| db.execute_batch("PRAGMA query_only=ON"))
        .unwrap();
    assert_eq!(
        remember_name(&mut m, &id, Some("Phone Pro"), true),
        Some("Phone Pro")
    );
    assert_eq!(m.preferences[&id].broadcast, "Phone");
    m.db.read(|db| db.execute_batch("PRAGMA query_only=OFF"))
        .unwrap();
    remember_name(&mut m, &id, Some("Phone Pro"), true);
    assert_eq!(m.preferences[&id].broadcast, "Phone Pro");
}

#[test]
fn batch_prompt_lists_only_the_first_four_names() {
    assert_eq!(preview(&["a".into(), "b".into()]), "a\nb");
    let names = (1..=6).map(|n| n.to_string()).collect::<Vec<_>>();
    assert_eq!(preview(&names), "1\n2\n3\n4\n…");
}

struct Downloads;
struct Row(Publication);
impl PendingPublication for Row {
    fn commit(&mut self) -> std::result::Result<Publication, &'static str> {
        Ok(self.0.clone())
    }
}
impl ReceiveDestination for Downloads {
    fn check_space(&self, _: u64) -> std::result::Result<(), &'static str> {
        Ok(())
    }
    fn prepare(
        &self,
        path: &Path,
        offer: &Offer,
        _: &dyn Fn() -> bool,
    ) -> std::result::Result<Box<dyn PendingPublication>, &'static str> {
        assert_eq!(fs::read(path).unwrap(), offer.name.as_bytes());
        Ok(Box::new(Row(Publication {
            name: offer.name.clone(),
            size: offer.size,
            uri: format!("content://downloads/{}", offer.id),
        })))
    }
}

struct Loopback {
    pc: Shared,
    phone: Shared,
    windows: Session,
    android: Session,
    pc_runtime: PeerRuntime,
    phone_runtime: PeerRuntime,
    link: peer_runtime::ConnectedPeer,
}

async fn worker_sessions(
    root: &Path,
    pc: &Shared,
    phone: &Shared,
    local: peer_runtime::ConnectedPeer,
    remote: peer_runtime::ConnectedPeer,
) -> (Session, Session) {
    let config = |central| Config {
        platform: if central { "windows" } else { "android" }.into(),
        network: "auto".into(),
        central,
        nonce: [0; 4],
        remote: None,
        inbox: root.join(if central { "left" } else { "right" }),
        kindle: false,
        disrupted: false,
    };
    let left = pc.lock().unwrap().recovery.clone();
    let right = phone.lock().unwrap().recovery.clone();
    let (tx, rx) = tokio::join!(
        Session::start_recoverable(local, config(true), None, left),
        Session::start_recoverable(remote, config(false), Some(Arc::new(Downloads)), right),
    );
    (tx.unwrap(), rx.unwrap())
}

async fn loopback(root: &Path) -> Loopback {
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
    let model = |name: &str| {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        Arc::new(Mutex::new(Model::load_named(&dir, name.into()).unwrap()))
    };
    let (pc, phone) = (model("left"), model("right"));
    let (windows, android) = worker_sessions(root, &pc, &phone, local.clone(), remote).await;
    Loopback {
        pc,
        phone,
        windows,
        android,
        pc_runtime: a,
        phone_runtime: b,
        link: local,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn preparation_projects_the_batch_before_any_core_update() {
    let dir = tempfile::tempdir().unwrap();
    let Loopback {
        pc,
        mut windows,
        android,
        ..
    } = loopback(dir.path()).await;
    {
        let mut model = pc.lock().unwrap();
        for (name, data) in [("left.txt", "one"), ("right.txt", "second")] {
            let path = dir.path().join(name);
            fs::write(&path, data).unwrap();
            model.draft.files.push(Item::new(path).unwrap());
        }
        start(&mut model, &mut windows, "phone", None).unwrap();
        let active = model.active.as_ref().unwrap();
        assert_eq!(active["name"], "left.txt");
        assert_eq!(active["size"], 9);
        assert_eq!(active["count"], 2);
        assert!(active["index"].is_null());
        assert_eq!(active["bytes"], 0);
    }
    tokio::join!(windows.shutdown(), android.shutdown());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn rejected_manifest_is_one_batch_on_both_sides_and_keeps_the_draft() {
    let temp = tempfile::tempdir().unwrap();
    let Loopback {
        pc,
        phone,
        mut windows,
        mut android,
        phone_runtime,
        ..
    } = loopback(temp.path()).await;
    for (name, contents) in [("one.txt", "one"), ("two.txt", "second")] {
        let path = temp.path().join(name);
        fs::write(&path, contents).unwrap();
        pc.lock()
            .unwrap()
            .draft
            .files
            .push(Item::new(path).unwrap());
    }
    let decide = async {
        for (ui, phase) in [(&pc, "waiting"), (&phone, "asking")] {
            let mut changes = ui.lock().unwrap().view_changed.subscribe();
            loop {
                let active = ui.lock().unwrap().snapshot()["tasks"][0]["active"].clone();
                if active["phase"] == phase {
                    assert_eq!(active["name"], "one.txt");
                    assert_eq!(active["size"], 9);
                    assert_eq!(active["index"], 1);
                    break;
                }
                changes.changed().await.unwrap();
            }
        }
        {
            let mut m = phone.lock().unwrap();
            let id = m.prompt.as_ref().unwrap()["id"].clone();
            m.act("respond", json!({"id":id,"value":"no"}), &phone_runtime)
                .unwrap();
        }
        for ui in [&pc, &phone] {
            let mut changes = ui.lock().unwrap().view_changed.subscribe();
            while ui.lock().unwrap().history.is_empty() {
                changes.changed().await.unwrap();
            }
            let mut m = ui.lock().unwrap();
            assert_eq!(m.history.len(), 1);
            assert_eq!(m.history[0]["name"], "/batch/2");
            assert_eq!(m.history[0]["size"], 9);
            assert_eq!(m.history[0]["status"], "rejected");
            assert!(m.completions.is_empty());
            m.restart = true;
            m.wake();
        }
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (sender, receiver, ()) = tokio::join!(
            exchange(&pc, "b", "phone", &mut windows, sending(&pc, "b")),
            exchange(&phone, "a", "pc", &mut android, Intent::Receive),
            decide,
        );
        sender.unwrap();
        receiver.unwrap();
    })
    .await
    .unwrap();
    assert_eq!(pc.lock().unwrap().draft.files.len(), 2);
    tokio::join!(windows.shutdown(), android.shutdown());
}

// Exercise both workers, a real peer connection and a fake Android publisher.
// The UI must approve the entire batch exactly once, then see both receipts.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn batch_approval_drives_both_queues_over_loopback() {
    let temp = tempfile::tempdir().unwrap();
    let Loopback {
        pc: left,
        phone: right,
        windows: mut tx,
        android: mut rx,
        phone_runtime: b,
        ..
    } = loopback(temp.path()).await;
    {
        let mut m = left.lock().unwrap();
        outbox::records(&m.root).unwrap();
        for (index, name) in ["one.txt", "two.txt"].iter().enumerate() {
            let item =
                outbox::import(&m.root, &format!("{index:032x}"), name, name.as_bytes()).unwrap();
            m.draft.files.push(item);
        }
    }
    let mut prompts = right.lock().unwrap().changed.subscribe();
    let approve = async {
        prompts.changed().await.unwrap();
        let mut receiver = right.lock().unwrap();
        let prompt = receiver.prompt.clone().unwrap();
        assert_eq!(prompt["message"], "one.txt\ntwo.txt");
        assert_eq!(prompt["count"], 2);
        receiver
            .act("respond", json!({"id":prompt["id"], "value":"yes"}), &b)
            .unwrap();
    };
    let send = async {
        exchange(&left, "b", "phone", &mut tx, sending(&left, "b")).await?;
        tx.shutdown().await;
        Ok::<_, String>(())
    };
    // The receiver observes the peer closing before its 6 s safety deadline.
    tokio::time::timeout(Duration::from_secs(4), async {
        let (sent, received, ()) = tokio::join!(
            send,
            exchange(&right, "a", "pc", &mut rx, Intent::Receive),
            approve,
        );
        sent.unwrap();
        received.unwrap();
    })
    .await
    .unwrap();
    rx.shutdown().await;
    let mut sender = left.lock().unwrap();
    let mut receiver = right.lock().unwrap();
    assert_eq!(sender.history.len(), 2);
    assert_eq!(receiver.history.len(), 2);
    assert!(sender.history.iter().all(|r| r["status"] == "sent"));
    assert!(sender.draft.files.is_empty());
    assert!(!sender.busy && !receiver.busy);
    let sent = sender.snapshot()["completions"][0].clone();
    assert_eq!(sent["name"], "/batch/2");
    assert_eq!(sent["incoming"], false);
    assert_eq!(sender.snapshot()["completions"][0], sent);
    assert_eq!(receiver.snapshot()["completions"][0]["name"], "/batch/2");
    assert_eq!(receiver.snapshot()["completions"][0]["incoming"], true);
    assert!(
        receiver
            .history
            .iter()
            .all(|r| r["status"] == "received" && r["shareable"] == true)
    );
    assert!(!receiver.snapshot().to_string().contains("content://"));
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn acknowledged_batch_files_stay_sent_when_clearing_the_draft_fails() {
    let temp = tempfile::tempdir().unwrap();
    let Loopback {
        pc,
        phone,
        mut windows,
        mut android,
        pc_runtime,
        ..
    } = loopback(temp.path()).await;
    let draft_root = {
        let mut m = pc.lock().unwrap();
        let files = ["first.txt", "second.txt"].map(|name| {
            let path = temp.path().join(name);
            fs::write(&path, name).unwrap();
            Item::new(path).unwrap()
        });
        m.draft(|draft| draft.files = files.into()).unwrap();
        m.db.write(|tx| {
            tx.execute_batch(
                "CREATE TRIGGER reject_delete BEFORE DELETE ON draft
            BEGIN SELECT RAISE(ABORT,'simulated draft failure'); END;",
            )
        })
        .unwrap();
        m.root.clone()
    };
    let receive_operation = {
        let mut m = phone.lock().unwrap();
        m.preferences.entry("pc".into()).or_default().automatic = true;
        m.operation_id.clone()
    };
    let send = async {
        exchange(&pc, "phone", "phone", &mut windows, sending(&pc, "phone")).await?;
        windows.shutdown().await;
        Ok::<_, String>(())
    };
    tokio::time::timeout(Duration::from_secs(8), async {
        tokio::try_join!(
            send,
            exchange(&phone, "pc", "pc", &mut android, Intent::Receive)
        )
    })
    .await
    .unwrap()
    .unwrap();
    android.shutdown().await;

    let mut sender = pc.lock().unwrap();
    assert!(sender.draft.files.is_empty());
    assert_eq!(sender.history.len(), 2);
    assert!(sender.history.iter().all(|entry| entry["status"] == "sent"));
    assert_eq!(sender.completions.last().unwrap()["name"], "/batch/2");
    assert_eq!(sender.error.as_deref(), Some("sent_queue_error"));
    assert!(!sender.snapshot().to_string().contains("sentItem"));

    sender
        .db
        .write(|tx| tx.execute_batch("DROP TRIGGER reject_delete"))
        .unwrap();
    let reload = || Model::load_named(&draft_root, "pc".into()).unwrap();
    assert!(reload().draft.files.is_empty());
    sender.act("clear", json!({}), &pc_runtime).unwrap();
    let mut reopened = reload();
    let snapshot = reopened.snapshot();
    assert_eq!(snapshot["files"], json!([]));
    assert_eq!(snapshot["history"], json!([]));
    let receiver = phone.lock().unwrap();
    assert_eq!(receiver.operation_id, receive_operation);
    assert_eq!(receiver.history.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn dialing_snapshot_uses_authenticated_policy_and_excludes_later_shares() {
    let temp = tempfile::tempdir().unwrap();
    let Loopback {
        pc,
        phone,
        mut windows,
        mut android,
        ..
    } = loopback(temp.path()).await;
    let intent = {
        let mut m = pc.lock().unwrap();
        // A stale preference predicts a Kindle. The authenticated Android
        // session must rebuild the offer with the general route policy.
        m.preferences.entry("phone".into()).or_default().platform = "kindle".into();
        for name in ["payload.bin", "later.txt"] {
            fs::write(temp.path().join(name), name.as_bytes()).unwrap();
        }
        m.draft
            .files
            .push(Item::new(temp.path().join("payload.bin")).unwrap());
        let job = Preflight::start(&m, "phone");
        m.draft
            .files
            .push(Item::new(temp.path().join("later.txt")).unwrap());
        Intent::Send(job)
    };
    phone
        .lock()
        .unwrap()
        .preferences
        .entry("pc".into())
        .or_default()
        .automatic = true;
    let send = async {
        exchange(&pc, "phone", "phone", &mut windows, intent).await?;
        windows.shutdown().await;
        Ok::<_, String>(())
    };
    tokio::time::timeout(Duration::from_secs(4), async {
        tokio::try_join!(
            send,
            exchange(&phone, "pc", "pc", &mut android, Intent::Receive)
        )
    })
    .await
    .unwrap()
    .unwrap();
    android.shutdown().await;
    let m = pc.lock().unwrap();
    assert_eq!(m.history.len(), 1);
    assert_eq!(m.draft.files.len(), 1);
    assert_eq!(m.draft.files[0].name, "later.txt");
}

async fn phone_to_pc(size: u64, preparation: Duration) {
    use std::io::{Seek, SeekFrom, Write};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let Loopback {
        pc,
        phone,
        mut windows,
        mut android,
        ..
    } = loopback(root).await;
    let source = root.join("right/payload.bin");
    {
        let mut file = fs::File::create(&source).unwrap();
        file.seek(SeekFrom::Start(size - 1)).unwrap();
        file.write_all(&[0x7e]).unwrap();
    }
    phone
        .lock()
        .unwrap()
        .draft
        .files
        .push(Item::new(source).unwrap());
    pc.lock()
        .unwrap()
        .preferences
        .entry("b".into())
        .or_default()
        .automatic = true;
    // A slow preflight hash produces no offer or progress events at the receiver.
    let send = async {
        tokio::time::sleep(preparation).await;
        assert!(pc.lock().unwrap().busy);
        let outcome = exchange(&phone, "a", "pc", &mut android, sending(&phone, "a")).await;
        android.shutdown().await;
        outcome
    };
    let receive = async {
        exchange(&pc, "b", "phone", &mut windows, Intent::Receive).await?;
        assert!(
            !pc.lock().unwrap().history.is_empty(),
            "receiver left before the offer"
        );
        Ok(())
    };
    tokio::try_join!(send, receive).unwrap();
    assert_eq!(pc.lock().unwrap().history[0]["status"], "received");
    assert_eq!(phone.lock().unwrap().history[0]["status"], "sent");
    assert!(phone.lock().unwrap().draft.files.is_empty());
    assert_eq!(
        fs::metadata(root.join("left/payload.bin")).unwrap().len(),
        size
    );
    windows.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn retry_only_schedules_the_interrupted_queue_and_honors_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let Loopback {
        pc,
        phone,
        mut windows,
        mut android,
        pc_runtime: a,
        phone_runtime: b,
        link,
    } = loopback(dir.path()).await;
    let source = dir.path().join("send.bin");
    fs::File::create(&source)
        .unwrap()
        .set_len(32 << 20)
        .unwrap();
    let first = dir.path().join("first.txt");
    let last = dir.path().join("last.txt");
    fs::write(&first, b"first publication").unwrap();
    fs::write(&last, b"last publication").unwrap();
    phone.lock().unwrap().draft.files = [first, source, last]
        .into_iter()
        .map(|path| Item::new(path).unwrap())
        .collect();
    let interrupt = async {
        let Some(Update::BatchOffer { summary, .. }) = windows.next().await else {
            panic!("expected batch")
        };
        windows.command(Command::Accept(summary.id)).unwrap();
        loop {
            match windows.next().await {
                Some(Update::Receiving(offer)) if offer.name == "send.bin" => break,
                Some(_) => {}
                None => panic!("interrupted item never started"),
            }
        }
        assert!(matches!(
            windows.next().await,
            Some(Update::OpeningPipe { .. })
        ));
        assert!(matches!(
            windows.next().await,
            Some(Update::Streaming { .. })
        ));
        assert!(matches!(
            windows.next().await,
            Some(Update::Progress { .. })
        ));
        link.close();
        while let Some(event) = windows.next().await {
            if let Update::TransferError(error) = event {
                assert_eq!(error, "interrupted");
                return;
            }
        }
        panic!("missing interruption");
    };
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            exchange(
                &phone,
                "pc-id",
                "pc",
                &mut android,
                sending(&phone, "pc-id")
            ),
            interrupt
        )
    })
    .await
    .unwrap();
    outcome.unwrap();
    {
        let mut m = phone.lock().unwrap();
        assert_eq!(m.active.as_ref().unwrap()["phase"], "reconnecting");
        assert_eq!(m.draft.files.len(), 2);
        assert_eq!(m.history.len(), 1);
        assert!(m.completions.is_empty());
        let extra = dir.path().join("new.txt");
        fs::write(&extra, b"unrelated").unwrap();
        m.draft.files.push(Item::new(extra).unwrap());
        let pending = m.reconnect.as_ref().unwrap();
        assert_eq!(pending.files.len(), 2);
        assert_eq!(pending.total, 3);
        let mut job = std::mem::replace(&mut m.current, crate::host::Operation::idle());
        job.target = "pc-id".into();
        let id = job.operation_id.clone();
        let expiry = job.expires;
        m.retry_job(job, true);
        m.schedule();
        assert!(m.current.request.is_none());
        assert_eq!(m.queue[0].task()["canRetry"], true);
        m.task_action("retry", &id).unwrap();
        assert_eq!(m.current.expires, expiry);
        assert_eq!(m.request.take(), Some(("pc-id".into(), true)));
        assert!(m.allow_direct());
        let retry = m.reconnect.as_mut().unwrap();
        retry.manual = false;
        retry.attempts = 0;
        assert!(!m.allow_direct());
        let mut lifecycle = lifecycle::Lifecycle.state_machine();
        let exit = lifecycle::RoundExit {
            result: Ok(()),
            established: true,
            cleanup_ok: true,
        };
        let round_ended = |attempts, cancelled| lifecycle::Event::RoundEnded {
            exit: exit.clone(),
            attempts,
            cancelled,
        };
        m.cancel = true;
        lifecycle.handle(&round_ended(Some(0), m.cancel));
        assert!(matches!(
            lifecycle.state(),
            lifecycle::State::Finalizing { .. }
        ));
        assert!(m.request.is_none());
        lifecycle.handle(&lifecycle::Event::Finalized);
        m.cancel = false;
        for delay in [1, 2, 4] {
            let attempts = m.reconnect.as_ref().map(|retry| retry.attempts);
            lifecycle.handle(&round_ended(attempts, m.cancel));
            assert!(
                matches!(lifecycle.state(), lifecycle::State::Backoff { delay: actual, .. }
                if *actual == Duration::from_secs(delay))
            );
            lifecycle::begin_retry(&mut m);
            assert_eq!(m.request.take(), Some(("pc-id".into(), true)));
            lifecycle.handle(&lifecycle::Event::RetryElapsed);
        }
        let attempts = m.reconnect.as_ref().map(|retry| retry.attempts);
        lifecycle.handle(&round_ended(attempts, m.cancel));
        assert!(matches!(
            lifecycle.state(),
            lifecycle::State::Finalizing { .. }
        ));
        assert!(m.request.is_none());
    }
    tokio::join!(windows.shutdown(), android.shutdown());

    // Let the last scheduled attempt connect. Both workers use the original
    // identities and model, including the extra file added during backoff.
    let mut host = b.host_quic("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let local = a
        .client()
        .connect_with_policy(
            host.local_addr(),
            b.peer_id(),
            peer_runtime::TransportPolicy::QuicOnly,
        )
        .await
        .unwrap();
    let remote = host.accept().await.unwrap();
    let (mut windows, mut android) = worker_sessions(dir.path(), &pc, &phone, local, remote).await;
    pc.lock()
        .unwrap()
        .preferences
        .entry("phone-id".into())
        .or_default()
        .automatic = true;
    let send = async {
        let outcome = exchange(
            &phone,
            "pc-id",
            "pc",
            &mut android,
            sending(&phone, "pc-id"),
        )
        .await;
        android.shutdown().await;
        outcome
    };
    tokio::time::timeout(Duration::from_secs(18), async {
        tokio::try_join!(
            send,
            exchange(&pc, "phone-id", "phone", &mut windows, Intent::Receive)
        )
    })
    .await
    .unwrap()
    .unwrap();
    windows.shutdown().await;
    let sender = phone.lock().unwrap();
    assert!(sender.reconnect.is_none());
    assert_eq!(sender.history.len(), 3);
    assert_eq!(sender.history[0]["status"], "sent");
    assert_eq!(sender.draft.files.len(), 1);
    assert_eq!(sender.draft.files[0].name, "new.txt");
    assert_eq!(sender.completions.last().unwrap()["name"], "/batch/3");
    assert_eq!(pc.lock().unwrap().history.len(), 2);
    assert_eq!(
        fs::metadata(dir.path().join("left/send.bin"))
            .unwrap()
            .len(),
        32 << 20
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn incoming_offer_after_slow_preparation() {
    tokio::time::timeout(
        Duration::from_secs(25),
        phone_to_pc(1024, Duration::from_secs(7)),
    )
    .await
    .unwrap();
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn tray_preserves_pending_offer_and_cancel_can_target_it_before_file_selection() {
    let temp = tempfile::tempdir().unwrap();
    let Loopback {
        pc,
        mut windows,
        android,
        pc_runtime,
        ..
    } = loopback(temp.path()).await;
    {
        let mut wait = std::pin::pin!(exchange(&pc, "b", "phone", &mut windows, Intent::Receive));
        let tick = Duration::from_millis(200);
        assert!(tokio::time::timeout(tick, &mut wait).await.is_err());
        {
            let mut m = pc.lock().unwrap();
            assert!(m.busy && m.active.is_none() && m.prompt.is_none());
            m.set_tray(true);
        }
        assert!(tokio::time::timeout(tick, &mut wait).await.is_err());
        {
            let mut m = pc.lock().unwrap();
            let id = m.operation_id.clone();
            m.act("cancel", json!({"id":id}), &pc_runtime).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(1), wait)
            .await
            .unwrap()
            .unwrap();
        assert!(pc.lock().unwrap().history.is_empty());
    }
    tokio::join!(windows.shutdown(), android.shutdown());
}

#[test]
fn a_delayed_cancel_cannot_cancel_a_newly_queued_send() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = PeerRuntime::open(temp.path().join("runtime")).unwrap();
    let mut model = Model::load_named(temp.path(), "test".into()).unwrap();
    model
        .peers
        .push(json!({"id":"phone","paired":true,"online":true}));
    let source = temp.path().join("document.txt");
    fs::write(&source, b"document").unwrap();
    model.draft.files.push(Item::new(source).unwrap());
    model.act("send", json!({"id":"phone"}), &runtime).unwrap();
    let old = model.operation_id.clone();
    model.busy = false;
    model.act("cancel", json!({"id":old}), &runtime).unwrap();
    assert!(!model.cancel);

    model.act("send", json!({"id":"phone"}), &runtime).unwrap();
    let current = model.operation_id.clone();
    assert_ne!(old, current);
    model.act("cancel", json!({"id":old}), &runtime).unwrap();
    assert!(!model.cancel);
    assert_eq!(model.request, Some(("phone".into(), true)));
    model
        .act("cancel", json!({"id":current}), &runtime)
        .unwrap();
    assert!(model.cancel);
    assert!(model.request.is_none());
}

#[tokio::test]
async fn hiding_a_foreground_only_prompt_wakes_its_pending_approval() {
    let temp = tempfile::tempdir().unwrap();
    let ui = Arc::new(Mutex::new(
        Model::load_named(temp.path(), "test".into()).unwrap(),
    ));
    let mut changed = ui.lock().unwrap().changed.subscribe();
    let context = ui.clone();
    let approval = tokio::task::spawn_blocking(move || {
        question(
            &context,
            json!({"kind":"confirm"}),
            Instant::now() + Duration::from_secs(10),
            None,
            true,
        )
    });
    tokio::time::timeout(Duration::from_secs(2), changed.changed())
        .await
        .unwrap()
        .unwrap();
    ui.lock().unwrap().set_foreground(false);
    let error = tokio::time::timeout(Duration::from_secs(2), approval)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    let model = ui.lock().unwrap();
    assert!(model.prompt.is_none());
    assert!(model.response.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "streams 3 GiB and needs space for the source and destination"]
async fn android_to_windows_three_gib() {
    tokio::time::timeout(
        Duration::from_secs(900),
        phone_to_pc(3 << 30, Duration::from_secs(11)),
    )
    .await
    .unwrap();
}
