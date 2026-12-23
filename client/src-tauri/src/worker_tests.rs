use super::*;
use crate::host::outbox;
use demo_core::{Offer, PendingPublication, Publication, ReceiveDestination};
use std::{fs, path::Path, sync::Mutex};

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

// Exercise both workers, a real peer connection and a fake Android publisher.
// The UI must approve the entire batch exactly once, then see both receipts.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn batch_approval_drives_both_queues_over_loopback() {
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
    let (tx, rx) = tokio::join!(
        Session::start(local, config(true)),
        Session::start_with_destination(remote, config(false), Arc::new(Downloads)),
    );
    let (mut tx, mut rx) = (tx.unwrap(), rx.unwrap());
    let model = |name: &str| {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        Arc::new(Mutex::new(Model::load_named(&dir, name.into()).unwrap()))
    };
    let left = model("left");
    let right = model("right");
    {
        let mut m = left.lock().unwrap();
        outbox::records(&m.root).unwrap();
        for (index, name) in ["one.txt", "two.txt"].iter().enumerate() {
            let item =
                outbox::import(&m.root, &format!("{index:032x}"), name, name.as_bytes()).unwrap();
            m.draft.files.push(item);
        }
    }
    let approve = async {
        let mut approved = false;
        loop {
            tokio::time::sleep(Duration::from_millis(15)).await;
            let mut sender = left.lock().unwrap();
            let mut receiver = right.lock().unwrap();
            if let Some(prompt) = receiver.prompt.clone() {
                assert!(!approved);
                assert_eq!(prompt["message"], "one.txt\ntwo.txt");
                assert_eq!(prompt["count"], 2);
                receiver
                    .act("respond", json!({"id":prompt["id"], "value":"yes"}), &b)
                    .unwrap();
                approved = true;
            }
            if sender.history.len() == 2 && receiver.history.len() == 2 {
                assert!(approved);
                assert!(sender.history.iter().all(|r| r["status"] == "已发送"));
                assert!(sender.draft.files.is_empty());
                assert!(
                    receiver
                        .history
                        .iter()
                        .all(|r| r["status"] == "已接收" && r["shareable"] == true)
                );
                assert!(!receiver.snapshot().to_string().contains("content://"));
                sender.cancel = true;
                receiver.cancel = true;
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(15), async {
        let (sent, received, ()) = tokio::join!(
            exchange(&left, "b", "phone", &mut tx, true),
            exchange(&right, "a", "pc", &mut rx, false),
            approve,
        );
        sent.unwrap();
        received.unwrap();
    })
    .await
    .unwrap();
    tokio::join!(tx.shutdown(), rx.shutdown());
}
