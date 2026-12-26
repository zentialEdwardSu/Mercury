//! The Kindle helper reports ROUND_ENDED as a clean Stopped event. The SDK
//! collapses that and adapter failures into the same I/O error when BLE is
//! the only source. Preserve the typed event for that picker only.
use peer_platform::{BleDriver, BleEvent, BleGeneration, BleLinkId, BleRole, CandidateId};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

pub(super) struct BleRound {
    driver: Arc<dyn BleDriver>,
    generation: AtomicU64,
    ended: Arc<AtomicBool>,
}

impl BleRound {
    pub fn new(driver: Arc<dyn BleDriver>, ended: Arc<AtomicBool>) -> Self {
        Self {
            driver,
            generation: AtomicU64::new(0),
            ended,
        }
    }
}

// Kindle is central-only. Leave candidate validation, selection, and radio
// shutdown to the SDK and the original driver.
impl BleDriver for BleRound {
    fn start_discovery_scan(&self, generation: BleGeneration) -> io::Result<()> {
        self.ended.store(false, Ordering::Release);
        self.driver.start_discovery_scan(generation)?;
        self.generation.store(generation.0, Ordering::Release);
        Ok(())
    }

    fn next_event(&self, timeout: Duration) -> io::Result<Option<BleEvent>> {
        let event = self.driver.next_event(timeout)?;
        if let Some(BleEvent::Stopped { generation }) = &event
            && generation.0 == self.generation.load(Ordering::Acquire)
        {
            self.ended.store(true, Ordering::Release);
        }
        Ok(event)
    }

    fn roles(&self) -> Vec<BleRole> {
        self.driver.roles()
    }
    fn supports_confirmed_stop(&self) -> bool {
        self.driver.supports_confirmed_stop()
    }
    fn start_scan(&self, g: BleGeneration) -> io::Result<()> {
        self.driver.start_scan(g)
    }
    fn start_advertising(&self, g: BleGeneration, hint: Option<&[u8]>) -> io::Result<()> {
        self.driver.start_advertising(g, hint)
    }
    fn connect_discovered(
        &self,
        g: BleGeneration,
        id: CandidateId,
        hint: [u8; 10],
    ) -> io::Result<()> {
        self.driver.connect_discovered(g, id, hint)
    }
    fn connect(&self, g: BleGeneration, id: CandidateId) -> io::Result<()> {
        self.driver.connect(g, id)
    }
    fn send(&self, g: BleGeneration, link: BleLinkId, bytes: &[u8]) -> io::Result<()> {
        self.driver.send(g, link, bytes)
    }
    fn disconnect(&self, g: BleGeneration, link: BleLinkId) -> io::Result<()> {
        self.driver.disconnect(g, link)
    }
    fn stop(&self, g: BleGeneration) -> io::Result<()> {
        self.driver.stop(g)
    }
}
