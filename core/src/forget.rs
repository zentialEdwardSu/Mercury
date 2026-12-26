//! Keep the pairing until both apps acknowledge the same authenticated exchange.
use crate::database::{DeviceStore, Removal, SqliteStore};
use peer_runtime::PeerId;
use std::{
    collections::BTreeMap,
    io,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

struct Queue {
    store: Arc<dyn DeviceStore>,
    entries: BTreeMap<PeerId, Removal>,
    retry: BTreeMap<PeerId, Instant>,
}

#[derive(Clone)]
pub struct ForgetQueue(Arc<Mutex<Queue>>);

impl ForgetQueue {
    pub fn open(root: &Path) -> io::Result<Self> {
        Self::with_store(Arc::new(SqliteStore::open(root)?))
    }

    pub fn with_store(store: Arc<dyn DeviceStore>) -> io::Result<Self> {
        let entries = store.removals()?;
        Ok(Self(Arc::new(Mutex::new(Queue {
            store,
            entries,
            retry: BTreeMap::new(),
        }))))
    }

    pub fn request(&self, peer: PeerId) -> io::Result<()> {
        self.prepare(peer)?;
        self.0.lock().unwrap().retry.remove(&peer);
        Ok(())
    }

    pub(crate) fn prepare(&self, peer: PeerId) -> io::Result<()> {
        let mut q = self.0.lock().unwrap();
        if !q.entries.contains_key(&peer) {
            q.store.request_removal(peer)?;
            q.entries.insert(peer, Removal::Pending);
        }
        Ok(())
    }

    pub fn pending(&self, peer: PeerId) -> bool {
        self.0.lock().unwrap().entries.contains_key(&peer)
    }

    /// Throttle automatic connections, including repeated discovery updates.
    pub fn claim(&self, peer: PeerId) -> bool {
        let mut q = self.0.lock().unwrap();
        let now = Instant::now();
        if q.entries.get(&peer) != Some(&Removal::Pending)
            || q.retry.get(&peer).is_some_and(|t| *t > now)
        {
            return false;
        }
        q.retry.insert(peer, now + Duration::from_secs(30));
        true
    }

    pub(crate) fn confirm(&self, peer: PeerId) -> io::Result<()> {
        let mut q = self.0.lock().unwrap();
        q.store.confirm_removal(peer)?;
        q.entries.insert(peer, Removal::Confirmed);
        Ok(())
    }

    /// Replay cleanup after a crash between the receipt and local revocation.
    pub fn confirmed(&self) -> Vec<PeerId> {
        self.0
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter_map(|(id, state)| (*state == Removal::Confirmed).then_some(*id))
            .collect()
    }

    pub fn finish(&self, peer: PeerId) -> io::Result<()> {
        let mut q = self.0.lock().unwrap();
        q.store.finish_removal(peer)?;
        q.entries.remove(&peer);
        q.retry.remove(&peer);
        Ok(())
    }
}
