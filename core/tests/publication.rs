use mercury_core::{
    Command, Config, Offer, PendingPublication, Publication, ReceiveDestination, Session, Update,
};
use peer_runtime::{ConnectedPeer, Event, PeerRuntime};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{Arc, mpsc},
    time::Duration,
};
use tokio::{sync::mpsc as async_mpsc, time::timeout};

struct Destination(async_mpsc::UnboundedSender<mpsc::Sender<bool>>);

impl ReceiveDestination for Destination {
    fn check_space(&self, _: u64) -> Result<(), &'static str> {
        Ok(())
    }

    fn prepare(
        &self,
        _: &Path,
        offer: &Offer,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn PendingPublication>, &'static str> {
        Ok(Box::new(Pending(self.0.clone(), offer.clone())))
    }
}

struct Pending(async_mpsc::UnboundedSender<mpsc::Sender<bool>>, Offer);

impl PendingPublication for Pending {
    fn commit(&mut self) -> Result<Publication, &'static str> {
        let (release, decision) = mpsc::channel();
        self.0.send(release).map_err(|_| "io")?;
        if !decision
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "io")?
        {
            return Err("io");
        }
        Ok(Publication {
            name: self.1.name.clone(),
            size: self.1.size,
            uri: "content://test/downloads/1".into(),
        })
    }
}

async fn request(peer: &ConnectedPeer, request: Value) -> Value {
    let answer = peer
        .call(serde_json::to_vec(&request).unwrap())
        .await
        .unwrap();
    serde_json::from_slice(&answer).unwrap()
}

async fn outcome(receiver: &mut Session) -> Update {
    loop {
        let update = receiver.next().await.unwrap();
        if !update.is_activity() {
            return update;
        }
    }
}

fn offer(id: &str, name: &str) -> Value {
    json!({"id":id,"name":name,"kind":"file","size":4,
        "sha256":hex::encode(Sha256::digest(b"data"))})
}

fn file_offer(mut offer: Value) -> Value {
    offer["v"] = 3.into();
    offer["op"] = "file.offer".into();
    offer
}

async fn connect(
    root: &Path,
) -> (
    ConnectedPeer,
    Session,
    async_mpsc::UnboundedReceiver<mpsc::Sender<bool>>,
) {
    let a = PeerRuntime::open(root.join("a")).unwrap();
    let b = PeerRuntime::open(root.join("b")).unwrap();
    let mut host = b.host_quic("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let invite = host.open_invitation().unwrap();
    let sender = a
        .client()
        .pair(host.local_addr(), invite.code())
        .await
        .unwrap();
    let remote = host.accept().await.unwrap();
    let config = Config {
        platform: "windows".into(),
        network: "lan".into(),
        central: false,
        nonce: [0; 4],
        remote: None,
        inbox: root.join("inbox"),
        kindle: false,
        disrupted: false,
    };
    let (started, committing) = async_mpsc::unbounded_channel();
    let (hello, receiver) = tokio::join!(
        request(
            &sender,
            json!({"v":3,"op":"mercury.hello","platform":"windows","network":"lan","seen":"00000000"})
        ),
        Session::start_with_destination(remote, config, Arc::new(Destination(started))),
    );
    assert_eq!(hello["ok"], true);
    (sender, receiver.unwrap(), committing)
}

async fn send_file(
    sender: &ConnectedPeer,
    receiver: &mut Session,
    id: &str,
    batch: bool,
) -> peer_runtime::Pipe {
    let (reply, ()) = tokio::join!(request(sender, file_offer(offer(id, "first.txt"))), async {
        match outcome(receiver).await {
            Update::Receiving(_) if batch => {}
            Update::Offer(offer) if !batch => receiver.command(Command::Accept(offer.id)).unwrap(),
            other => panic!("unexpected offer update: {other:?}"),
        }
    });
    assert_eq!(reply["ok"], true);
    let mut pipe = sender
        .open_pipe(&format!("mercury.file.v3/{id}"))
        .await
        .unwrap();
    pipe.write_all(b"data").await.unwrap();
    pipe.finish().await.unwrap();
    pipe
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn cancellation_waits_for_the_actual_publication_outcome() {
    timeout(Duration::from_secs(20), async {
        let temp = tempfile::tempdir().unwrap();
        let (sender, mut receiver, mut committing) = connect(temp.path()).await;

        for (id, succeeds, batch) in [("a1", true, false), ("a2", false, false), ("a3", true, true)] {
            let id = id.repeat(16);
            let first = offer(&id, "first.txt");
            let next = offer(&"a4".repeat(16), "next.txt");
            let batch_id = "a5".repeat(16);
            if batch {
                let manifest = json!([first, next]).to_string();
                let (reply, ()) = tokio::join!(
                    request(&sender, json!({"v":3,"op":"batch.offer","id":batch_id,"manifest":manifest})),
                    async {
                        let Update::BatchOffer { summary, .. } = outcome(&mut receiver).await else {
                            panic!("missing batch offer");
                        };
                        receiver.command(Command::Accept(summary.id)).unwrap();
                    },
                );
                assert_eq!(reply["ok"], true);
            }
            let mut pipe = send_file(&sender, &mut receiver, &id, batch).await;
            let release = committing.recv().await.unwrap();
            if batch {
                receiver.command(Command::Cancel).unwrap();
                timeout(Duration::from_secs(1), async {
                    while request(&sender, json!({"v":3,"op":"file.status","id":batch_id})).await["state"] != "cancelled" {
                        tokio::task::yield_now().await;
                    }
                }).await.unwrap();
            }
            let mut cancelling = Box::pin(request(&sender, json!({"v":3,"op":"file.cancel","id":id})));
            assert!(timeout(Duration::from_millis(80), &mut cancelling).await.is_err());
            let pending = timeout(Duration::from_secs(1), request(&sender, json!({"v":3,"op":"file.status","id":id}))).await;
            assert_eq!(pending.unwrap()["state"], "verifying");
            release.send(succeeds).unwrap();

            let terminal = cancelling.await;
            let mut receipt = Vec::new();
            while let Some(bytes) = pipe.read_chunk().await.unwrap() {
                receipt.extend(bytes);
            }
            assert_eq!(serde_json::from_slice::<Value>(&receipt).unwrap(), terminal);
            if succeeds {
                assert_eq!(terminal["state"], "saved");
                assert!(matches!(outcome(&mut receiver).await, Update::Published(_)));
            } else {
                assert_eq!(terminal["state"], "failed");
                assert_eq!(terminal["error"], "io");
                assert!(matches!(outcome(&mut receiver).await, Update::TransferError(e) if e == "io"));
            }
            if batch {
                assert!(matches!(outcome(&mut receiver).await, Update::TransferError(e) if e == "cancelled"));
                let cancel = loop {
                    match sender.next_event().await {
                        Some(Event::Call(cancel)) => break cancel,
                        Some(Event::Notification(_)) => continue,
                        _ => panic!("missing batch cancellation notification"),
                    }
                };
                let payload: Value = serde_json::from_slice(cancel.payload()).unwrap();
                assert_eq!(payload["op"], "file.cancel");
                assert_eq!(payload["id"], batch_id);
                cancel.reply(json!({"v":3,"ok":true,"id":batch_id,"state":"cancelled"}).to_string().into_bytes()).await.unwrap();
                assert_eq!(request(&sender, file_offer(next)).await["ok"], false);
            }
        }
        receiver.shutdown().await;
    }).await.unwrap();
}

#[tokio::test]
async fn disconnection_during_approval_is_not_a_local_cancel() {
    let temp = tempfile::tempdir().unwrap();
    let (sender, mut receiver, _) = connect(temp.path()).await;
    let request = file_offer(offer(&"cb".repeat(16), "pending.txt"));
    let payload = serde_json::to_vec(&request).unwrap();
    timeout(Duration::from_secs(5), async {
        let (_, ()) = tokio::join!(sender.call(payload), async {
            assert!(matches!(outcome(&mut receiver).await, Update::Offer(_)));
            sender.close();
        });
        assert!(
            matches!(outcome(&mut receiver).await, Update::TransferError(error) if error == "io")
        );
        assert!(matches!(outcome(&mut receiver).await, Update::Closed));
        receiver.shutdown().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn publication_deadline_closes_without_waiting_for_the_platform() {
    let temp = tempfile::tempdir().unwrap();
    let (sender, mut receiver, mut committing) = connect(temp.path()).await;
    let id = "bc".repeat(16);
    let mut pipe = send_file(&sender, &mut receiver, &id, false).await;
    let release = committing.recv().await.unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    assert!(matches!(
        timeout(Duration::from_secs(1), outcome(&mut receiver)).await.unwrap(),
        Update::TransferError(error) if error == "outcome_unknown"
    ));
    assert!(matches!(outcome(&mut receiver).await, Update::Closed));
    assert!(matches!(pipe.read_chunk().await, Ok(None) | Err(_)));
    receiver.shutdown().await;
    // A running commit was detached and is still free to report its result.
    release.send(true).unwrap();
}
