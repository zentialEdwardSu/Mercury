//! Windows-only, signed-out Xiaomi Share. Never turn a Lyra discovery
//! hint into a peer-connection identity or a persistent receive permission.
use super::*;
use mc_daemon::native_send::{self, SendOptions};
use mc_proto::did::DidShort;
use std::{
    net::{IpAddr, SocketAddr},
    thread,
    time::{Duration, Instant},
};

#[path = "mi/receive.rs"]
mod receive;
#[cfg(test)]
#[path = "mi/tests.rs"]
mod tests;

const IN: &str = "mi:in";
const OUT: &str = "mi:out";
const TTL: Duration = Duration::from_secs(14);

struct Device {
    did: String,
    name: String,
    address: SocketAddr,
    seen: Instant,
}

impl Device {
    fn row(&self, key: &str) -> Value {
        json!({"id":key,"name":self.name,"online":true,"paired":false,
               "auto":false,"protocol":"lyra","route":"lan"})
    }
}

pub(super) struct MiShare {
    enabled: bool,
    identity: DidShort,
    generation: u64,
    status: &'static str,
    #[cfg(test)]
    port: Option<u16>,
    devices: BTreeMap<String, Device>,
    pub(super) refresh: bool,
}

impl MiShare {
    pub(super) fn load(db: &SqliteStore) -> io::Result<Self> {
        let enabled = db.get("mi_share")?.unwrap_or(false);
        let did = match db.get::<String>("mi_did")? {
            Some(did) => did,
            None => {
                let did = mercury_core::random_id()[..8].to_ascii_uppercase();
                db.set("mi_did", &did)?;
                did
            }
        };
        Ok(Self {
            enabled,
            identity: DidShort::parse(&did).map_err(io::Error::other)?,
            generation: 0,
            status: if enabled { "starting" } else { "off" },
            #[cfg(test)]
            port: None,
            devices: BTreeMap::new(),
            refresh: true,
        })
    }
    pub(super) fn reload(&mut self) {
        self.generation += 1;
        self.refresh = true;
        self.devices.clear();
        self.status = if self.enabled { "starting" } else { "off" };
    }
    pub(super) fn row(&self, key: &str) -> Option<Value> {
        let d = self.devices.get(key)?;
        (self.enabled && d.seen.elapsed() < TTL).then(|| d.row(key))
    }
    pub(super) fn extend_snapshot(&self, mut snapshot: Value) -> Value {
        snapshot["miShare"] = self.status.into();
        if self.enabled {
            snapshot["peers"]
                .as_array_mut()
                .unwrap()
                .extend(self.devices.keys().filter_map(|key| self.row(key)));
        }
        snapshot
    }
    fn observe(&mut self, device: Device) -> bool {
        if let Some(d) = self
            .devices
            .values_mut()
            .find(|d| d.did == device.did && d.address == device.address && d.name == device.name)
        {
            d.seen = device.seen;
            return false;
        }
        // A changed endpoint gets a new opaque selection key. A queued file
        // must never follow a recycled address or a matching display name.
        self.devices.retain(|_, d| d.did != device.did);
        if self.devices.len() >= 128 {
            return false;
        }
        self.devices
            .insert(format!("mi:{}", mercury_core::random_id()), device);
        true
    }
}

impl Model {
    pub(super) fn set_mi_share(&mut self, enabled: bool) -> Result<()> {
        if enabled == self.mi.enabled {
            return Ok(());
        }
        if self
            .operations()
            .any(|o| o.busy && o.target.starts_with("mi:"))
        {
            return Err("busy".into());
        }
        self.db.set("mi_share", enabled).map_err(err)?;
        self.mi.enabled = enabled;
        self.mi.reload();
        self.wake();
        Ok(())
    }

    fn mi_status(&mut self, status: &'static str) {
        if self.mi.enabled && status != self.mi.status {
            self.mi.status = status;
            self.notify_view();
        }
    }
    fn finish_mi(&mut self, key: &str, error: Option<&str>) {
        self.swap_operation(key);
        if let Some(message) = error
            && let Some(active) = self.active.clone()
        {
            let peer = active["peer"].as_str().unwrap_or_default();
            let name = active["name"].as_str().unwrap_or_default();
            let incoming = key == IN;
            let status = if message == "rejected" {
                "rejected"
            } else {
                "failed"
            };
            self.history(name, self.current.size, peer, incoming, status);
            if message != "rejected" || !incoming {
                self.retain_failure(&active, message);
                self.error = Some(message.into());
            }
        }
        self.swap_operation(key);
        let job = self.jobs.remove(key).unwrap();
        self.partial(job);
        self.collect_payloads();
        self.schedule();
        self.notify_view();
        self.wake();
    }
}

// mDNS data comes from the network. Recheck the current Windows subnet at
// selection time too. Never allow the webview to supply an address or port.
fn on_lan(endpoint: SocketAddr) -> bool {
    let IpAddr::V4(ip) = endpoint.ip() else {
        return false;
    };
    if endpoint.port() == 0 || ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() {
        return false;
    }
    if ip.is_loopback() {
        return cfg!(test);
    }
    peer_platform_windows::windows_local_interfaces().is_ok_and(|interfaces| {
        interfaces.iter().any(|i| {
            let prefix = i.prefix_len();
            if i.kind != peer_runtime::PathKind::Lan || !(1..=31).contains(&prefix) {
                return false;
            }
            let mask = u32::MAX << (32 - prefix);
            let addr = u32::from(ip);
            let here = u32::from(i.address);
            addr != here
                && addr & mask == here & mask
                && (prefix == 31 || (addr & !mask != 0 && addr | mask != u32::MAX))
        })
    })
}

fn scan(ui: Shared) {
    let mut next = Instant::now();
    loop {
        let (generation, identity) = {
            let mut m = ui.lock().unwrap();
            while !m.stopping && (!m.mi.enabled || (!m.mi.refresh && Instant::now() < next)) {
                let wake = m.wake_blocking.clone();
                m = if m.mi.enabled {
                    wake.wait_timeout(m, next.saturating_duration_since(Instant::now()))
                        .unwrap()
                        .0
                } else {
                    wake.wait(m).unwrap()
                };
            }
            if m.stopping {
                return;
            }
            m.mi.refresh = false;
            (m.mi.generation, m.mi.identity)
        };
        let peers = native_send::discover_peers(identity, None, Duration::from_millis(1400));
        let mut observed = Vec::new();
        for p in peers.unwrap_or_default() {
            let Ok(ip) = p.ip.parse() else { continue };
            let address = SocketAddr::new(ip, p.port);
            if on_lan(address) {
                observed.push(Device {
                    name: if valid(&p.name) {
                        p.name
                    } else {
                        p.did.clone()
                    },
                    address,
                    did: p.did,
                    seen: Instant::now(),
                });
            }
        }
        let mut m = ui.lock().unwrap();
        if m.mi.enabled && generation == m.mi.generation {
            let count = m.mi.devices.len();
            m.mi.devices.retain(|_, d| d.seen.elapsed() < TTL);
            let mut changed = count != m.mi.devices.len();
            for d in observed {
                changed |= m.mi.observe(d);
            }
            if changed {
                m.notify_view();
            }
        }
        next = Instant::now() + Duration::from_secs(3);
    }
}

pub(super) fn spawn(ui: Shared, state: Storage) -> io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("mercury-mi".into())
        .spawn(move || {
            thread::scope(|scope| {
                scope.spawn(|| scan(ui.clone()));
                receive::run(&ui, &state);
            });
        })
}

// The service starts at most one blocking native sender at a time. The
// receiver and mDNS browser keep running throughout an outbound transfer.
fn start_next(ui: &Shared, m: &mut Model) {
    if m.jobs.contains_key(OUT) || !m.mi.enabled || m.installing || m.stopping {
        return;
    }
    let Some(index) = m.queue.iter().position(|o| o.target.starts_with("mi:")) else {
        return;
    };
    let mut job = m.queue.remove(index).unwrap();
    let endpoint =
        m.mi.devices
            .get(&job.target)
            .filter(|d| d.seen.elapsed() < TTL)
            .map(|d| d.address);
    job.stage = "waiting";
    job.active.as_mut().unwrap()["phase"] = "waiting".into();
    let selection = job.selection.clone();
    m.jobs.insert(OUT.into(), job);
    m.notify_view();
    let Some(peer) = endpoint else {
        m.finish_mi(OUT, Some("select_online"));
        return;
    };
    let options = SendOptions {
        identity: m.mi.identity,
        name: m.draft.name.clone(),
        peer,
        files: selection.iter().map(|item| item.path.clone()).collect(),
        timeout: Duration::from_secs(90),
        identity_bundle: None,
    };
    let ui = ui.clone();
    if thread::Builder::new()
        .name("mercury-mi-send".into())
        .spawn(move || {
            let result = send(&ui, &selection, &options);
            let mut m = ui.lock().unwrap();
            if result.is_ok() {
                m.swap_operation(OUT);
                let name = m.active.as_ref().unwrap()["peer"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                for item in &selection {
                    m.sent(item, &name);
                }
                m.complete_transfer(selection[0].display_name(), &name, false, selection.len());
                m.swap_operation(OUT);
            }
            m.finish_mi(OUT, result.err());
        })
        .is_err()
    {
        m.finish_mi(OUT, Some("mi_failed"));
    }
}

fn send(
    ui: &Shared,
    files: &[Item],
    options: &SendOptions,
) -> std::result::Result<(), &'static str> {
    if !on_lan(options.peer) {
        return Err("select_online");
    }
    // Keep each selected file open without delete/write sharing while the
    // native sender opens its readers by path.
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let mut guards = Vec::new();
    for file in files {
        let guard = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&file.path)
            .map_err(|_| "file_changed")?;
        if file.missing() || Model::stamp(&file.path).is_err() {
            return Err("file_changed");
        }
        guards.push(guard);
    }
    let mut index = 0;
    let mut previous = 0;
    let mut last_bytes = 0;
    let mut updated = Instant::now();
    let report = native_send::send_files_with_progress(options, |filename, bytes, size, _| {
        // Small files can emit two identical end samples, both at zero
        // bytes/sec. Advance only when the next file actually starts.
        while index + 1 < files.len()
            && (bytes < last_bytes
                || files[index].size != size
                || files[index].path.file_name() != Some(filename.as_ref()))
        {
            previous += files[index].size;
            index += 1;
            last_bytes = 0;
        }
        last_bytes = bytes;
        if bytes < size && updated.elapsed() < Duration::from_millis(100) {
            return;
        }
        updated = Instant::now();
        let mut m = ui.lock().unwrap();
        let op = m.jobs.get_mut(OUT).unwrap();
        op.stage = "sending";
        let active = op.active.as_mut().unwrap();
        active["name"] = filename.into();
        active["bytes"] = (previous + bytes).into();
        active["index"] = (index + 1).into();
        active["phase"] = if bytes == size {
            "awaitingReceipt"
        } else {
            "sending"
        }
        .into();
        m.notify_view();
    })
    .map_err(|e| {
        if e.to_string().contains("peer rejected file offer") {
            "rejected"
        } else {
            "mi_failed"
        }
    })?;
    if report.files_sent != files.len()
        || report.total_bytes != files.iter().map(|f| f.size).sum::<u64>()
    {
        return Err("mi_failed");
    }
    Ok(())
}
