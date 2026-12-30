//! Short-lived, process-local recovery for paired desktop and phone sessions.
use super::*;
use tempfile::NamedTempFile;

const PER_PEER: usize = 64;
const TTL: Duration = Duration::from_secs(300);

/// Unconfirmed manifest, created only after an accepted transfer loses its link.
pub struct Retry {
    pub(super) peer: peer_runtime::PeerId,
    pub(super) offers: Vec<Offer>,
}

pub(super) struct Partial {
    pub(super) file: NamedTempFile,
    pub(super) bytes: u64,
    pub(super) digest: Sha256,
}

struct Entry {
    peer: peer_runtime::PeerId,
    inbox: PathBuf,
    external: bool,
    offer: Offer,
    until: Instant,
    // Saved receipts have no open file.
    partial: Option<Partial>,
}

/// Keyed by authenticated identity and the random file ID of each batch.
/// Bound retained resources independently from the host's history.
#[derive(Clone, Default)]
pub struct Recovery(Arc<Mutex<VecDeque<Entry>>>, pub(super) storage::Trees);

impl Recovery {
    /// A new pairing with the same identity cannot resume an old transfer.
    pub fn discard(&self, peer: peer_runtime::PeerId, id: &str) {
        self.0
            .lock()
            .unwrap()
            .retain(|entry| entry.peer != peer || entry.offer.id != id);
    }
    pub fn forget(&self, peer: peer_runtime::PeerId) {
        let mut cache = self.0.lock().unwrap();
        cache.retain(|entry| entry.peer != peer);
        self.1.forget(peer);
    }

    fn store(&self, entry: Entry) {
        Self::insert(&mut self.0.lock().unwrap(), entry)
    }
    fn insert(cache: &mut VecDeque<Entry>, entry: Entry) {
        cache.retain(|v| {
            v.until > Instant::now() && (v.peer != entry.peer || v.offer.id != entry.offer.id)
        });
        let full = cache.iter().filter(|v| v.peer == entry.peer).count() >= PER_PEER;
        if full || cache.len() >= 256 {
            // Prefer evicting receipts, but a peer at its limit must evict its own entries.
            let remove = cache
                .iter()
                .enumerate()
                .filter(|(_, v)| !full || v.peer == entry.peer)
                .min_by_key(|(_, v)| v.partial.is_some())
                .unwrap()
                .0;
            cache.remove(remove);
        }
        cache.push_back(entry);
    }

    pub(super) fn remember(&self, app: &App, offer: &Offer, partial: Option<Partial>) {
        let until = Instant::now() + TTL;
        let holds_file = partial.is_some();
        self.store(Entry {
            peer: app.peer.peer_id(),
            inbox: app.c.inbox.clone(),
            external: app.destination.is_some(),
            offer: offer.clone(),
            until,
            partial,
        });
        // Receipt lookups already check the deadline. Only retained files
        // require an eager cleanup task, even if no more peers connect.
        if !holds_file {
            return;
        }
        let weak = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            tokio::time::sleep_until(until).await;
            if let Some(cache) = weak.upgrade() {
                let mut entry = cache.lock().unwrap();
                entry.retain(|v| v.until > Instant::now());
            }
        });
    }

    pub(super) fn claim(&self, app: &App, offer: &Offer) -> Result<Option<Partial>> {
        let mut cache = self.0.lock().unwrap();
        let index = cache
            .iter()
            .position(|e| {
                e.until > Instant::now()
                    && e.peer == app.peer.peer_id()
                    && e.inbox == app.c.inbox
                    && e.external == app.destination.is_some()
                    && e.offer.id == offer.id
            })
            .ok_or("unknown_id")?;
        let entry = &cache[index];
        if &entry.offer != offer {
            return Err("mismatch");
        }
        if entry.partial.is_none() {
            return Ok(None);
        }
        Ok(cache.remove(index).unwrap().partial)
    }

    pub(super) fn remember_late_saved(
        &self,
        peer: peer_runtime::PeerId,
        inbox: PathBuf,
        external: bool,
        offer: Offer,
        publication_started: Instant,
    ) {
        let mut cache = self.0.lock().unwrap();
        if cache.iter().any(|entry| {
            entry.peer == peer
                && entry.offer.id == offer.id
                && entry.until >= publication_started + TTL
        }) {
            return;
        }
        Self::insert(
            &mut cache,
            Entry {
                peer,
                inbox,
                external,
                offer,
                until: Instant::now() + TTL,
                partial: None,
            },
        );
    }
}

#[test]
fn late_publication_does_not_replace_a_newer_recovery_record() {
    let cache = Recovery::default();
    let earlier = Instant::now() - SECOND;
    let inbox = PathBuf::from("inbox");
    let offer = Offer {
        id: "a7".repeat(16),
        name: "current.txt".into(),
        size: 0,
        kind: "file".into(),
        sha256: "00".repeat(32),
    };
    cache.remember_late_saved([1; 32], inbox.clone(), true, offer.clone(), earlier);
    assert_eq!(cache.0.lock().unwrap().front().unwrap().offer, offer);
    cache.remember_late_saved(
        [2; 32],
        inbox,
        false,
        Offer {
            id: "a8".repeat(16),
            ..offer.clone()
        },
        earlier,
    );
    let cache = cache.0.lock().unwrap();
    assert_eq!(cache.len(), 2);
    let retained = cache.front().unwrap();
    assert_eq!(retained.peer, [1; 32]);
    assert_eq!(retained.offer, offer);
    assert!(retained.external && retained.partial.is_none());
}

#[test]
fn peer_churn_keeps_other_receipts() {
    let cache = Recovery::default();
    for i in 0..=PER_PEER + 2 {
        let peer = if i == 0 { [1; 32] } else { [2; 32] };
        let offer = Offer {
            id: format!("{i:032x}"),
            name: "a".into(),
            size: 0,
            kind: "file".into(),
            sha256: "00".repeat(32),
        };
        cache.remember_late_saved(peer, PathBuf::new(), false, offer, Instant::now());
    }
    let entries = cache.0.lock().unwrap();
    assert_eq!(entries.len(), PER_PEER + 1);
    assert_eq!(entries.front().unwrap().peer, [1; 32]);
}
