#[cfg(target_os = "android")]
use super::android::Transport;
#[cfg(windows)]
use super::desktop::transport::Transport;
use super::{Item, Model, Result, Shared, err};
use demo_core::{Command, Config, Session, Update};
use peer_platform::{BleDriver, LocalInterfaceLease};
use peer_platform::{BleRole, D1Authentication};
use peer_runtime::bootstrap::WifiDirectOptions;
use peer_runtime::{
    Device, DiscoveryEvent, DiscoveryOptions, Error, PeerRuntime, PeerSdk,
    bootstrap::{ConnectionRoute, SpakeInvitation},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) fn question(
    ui: &Shared,
    p: Value,
    until: Instant,
    stopped: &dyn Fn() -> bool,
) -> io::Result<String> {
    // A wireless permission callback may temporarily cover the pairing code.
    // Never consume the answer or clear the prompt of a later request.
    let (generation, code) = {
        let mut m = ui.lock().unwrap();
        if m.prompt.as_ref().is_some_and(|p| p["kind"] != "code") {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let code = m.prompt.take();
        m.ask(p);
        (m.prompt_generation, code)
    };
    while Instant::now() < until && !stopped() {
        {
            let mut m = ui.lock().unwrap();
            if m.prompt_generation != generation
                || m.cancel
                || (cfg!(target_os = "android") && !m.foreground)
            {
                break;
            }
            if let Some(v) = m.response.take() {
                if v == "yes" && m.foreground {
                    m.prompt = code;
                }
                return Ok(v);
            }
            if m.prompt.is_none() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(70));
    }
    let mut m = ui.lock().unwrap();
    if m.prompt_generation == generation {
        m.prompt = None;
        m.response = None;
    }
    Err(io::ErrorKind::Interrupted.into())
}
fn pairing(
    ui: &Shared,
    role: BleRole,
    until: Instant,
    stop: &dyn Fn() -> bool,
) -> io::Result<SpakeInvitation> {
    let remaining = || until.saturating_duration_since(Instant::now());
    if stop() || !ui.lock().unwrap().foreground {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if role == BleRole::Peripheral {
        let pin = SpakeInvitation::generate(remaining()).map_err(io::Error::other)?;
        let digits =
            std::str::from_utf8(pin.code().map_err(io::Error::other)?).map_err(io::Error::other)?;
        ui.lock()
            .unwrap()
            .ask(json!({"kind":"code","code":digits,"message":"在另一台设备输入配对码"}));
        Ok(pin)
    } else {
        let pin = question(
            ui,
            json!({"kind":"pin","message":"输入配对码"}),
            until,
            stop,
        )?;
        SpakeInvitation::new(&pin, remaining()).map_err(io::Error::other)
    }
}
fn key(d: &Device) -> String {
    match d.authentication() {
        D1Authentication::Resume(pin) => hex::encode(pin),
        _ => format!(
            "{:04x}-{}-{}",
            d.short_code().unwrap_or_default(),
            d.id().0,
            d.id().1
        ),
    }
}
fn rows(m: &mut Model, runtime: &PeerRuntime, observed: &BTreeMap<(u64, u64), Device>) {
    if !observed.is_empty() && m.error.as_deref() == Some("正在恢复设备发现") {
        m.error = None;
    }
    let mut peers = BTreeMap::new();
    for (pin, _) in runtime.paired_peers() {
        let id = hex::encode(pin);
        let pref = m.preferences.get(&id).cloned().unwrap_or_default();
        let name = if pref.broadcast.is_empty() {
            if pref.platform.is_empty() {
                format!("已配对 · {}", &id[..6])
            } else {
                pref.platform
            }
        } else {
            pref.broadcast
        };
        peers.insert(
            id.clone(),
            json!({"id":id,"name":name,"paired":true,"online":m.last_seen.get(&id).is_some_and(|t|t.elapsed()<Duration::from_secs(9)),"auto":pref.automatic}),
        );
    }
    for d in observed.values() {
        let id = key(d);
        let paired = peers.contains_key(&id);
        if paired {
            m.last_seen.insert(id.clone(), Instant::now());
        }
        if !paired && (!m.foreground || !matches!(d.authentication(), D1Authentication::Pair)) {
            continue;
        }
        let fallback = peers
            .get(&id)
            .and_then(|v| v["name"].as_str())
            .unwrap_or("附近设备");
        let name = d
            .display_name()
            .filter(|n| d.has_lan() || !fallback.starts_with(n))
            .unwrap_or(fallback)
            .to_owned();
        let auto = m.preferences.get(&id).is_some_and(|p| p.automatic);
        peers.insert(
            id.clone(),
            json!({"id":id,"name":name,"online":true,"paired":paired,"auto":auto}),
        );
    }
    m.peers = peers.into_values().collect();
}
pub(super) fn run(ui: Shared, runtime: PeerRuntime, transport: Transport) {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .build()
        .expect("runtime");
    rows(&mut ui.lock().unwrap(), &runtime, &BTreeMap::new());
    loop {
        let (foreground, name) = {
            let mut m = ui.lock().unwrap();
            if m.stopping {
                break;
            }
            m.restart = false;
            (m.foreground, m.draft.name.clone())
        };
        let mut round = Round {
            ui: &ui,
            runtime: &runtime,
            foreground,
            name,
            established: false,
            cleanup_ok: true,
        };
        let result = executor.block_on(transport.round(&mut round));
        let pause = result.is_err();
        {
            let mut m = ui.lock().unwrap();
            if let Err(e) = result
                && !m.cancel
            {
                if !e.contains("no discovery sources available") {
                    m.error = Some(e);
                } else if m.error.is_none() {
                    m.error = Some("正在恢复设备发现".into());
                }
            }
            if let Some(a) = m.active.take() {
                let status = if m.cancel { "已取消" } else { "未完成" };
                m.history(
                    a["name"].as_str().unwrap_or_default(),
                    a["size"].as_u64().unwrap_or_default(),
                    a["peer"].as_str().unwrap_or_default(),
                    a["incoming"] == true,
                    status,
                );
            }
            m.prompt_generation += 1;
            m.prompt = None;
            m.response = None;
            m.active = None;
            m.request = None;
            if m.stopping {
                break;
            }
            m.cancel = false;
            m.busy = false;
            rows(&mut m, &runtime, &BTreeMap::new());
        }
        std::thread::park_timeout(Duration::from_millis(if pause { 350 } else { 140 }));
    }
}
pub(super) struct Inbox {
    pub staging: std::path::PathBuf,
    pub disrupted: bool,
    pub destination: Option<Arc<dyn demo_core::ReceiveDestination>>,
}
pub(super) struct Round<'a> {
    pub ui: &'a Shared,
    pub runtime: &'a PeerRuntime,
    pub foreground: bool,
    name: String,
    pub established: bool,
    pub cleanup_ok: bool,
}
impl Round<'_> {
    pub fn sdk(
        &self,
        lan: Option<(Arc<dyn LocalInterfaceLease>, u8)>,
        direct: Option<WifiDirectOptions>,
        ble: Option<Arc<impl BleDriver + 'static>>,
    ) -> Result<(PeerSdk, DiscoveryOptions)> {
        let runtime = self.runtime;
        let options = DiscoveryOptions {
            udp: lan.is_some(),
            ble: ble.is_some(),
        };
        let sdk = match (lan, direct, ble) {
            (Some((lease, prefix)), Some(d), Some(b)) => {
                PeerSdk::automatic(runtime.clone(), b, lease, prefix, d)
            }
            (Some((interface, prefix)), _, Some(b)) => PeerSdk::new(
                runtime.clone(),
                b,
                ConnectionRoute::Lan { interface, prefix },
            ),
            (Some((lease, prefix)), _, None) => PeerSdk::lan(runtime.clone(), lease, prefix),
            (None, Some(d), Some(b)) => {
                PeerSdk::new(runtime.clone(), b, ConnectionRoute::WifiDirect(d))
            }
            _ => return Err("没有可用的网络".into()),
        }
        .with_device_name(&self.name)
        .map_err(err)?
        .with_foreground(self.foreground)
        .with_timeout(Duration::from_secs(75));
        let pairing_ui = self.ui.clone();
        Ok((
            sdk.with_pairing(move |role, until, stop| pairing(&pairing_ui, role, until, stop)),
            options,
        ))
    }
    // Always stop discovery before releasing either platform's network
    // resources, including when pairing, transfer or inbox setup failed.
    pub async fn serve(
        &mut self,
        mut sdk: PeerSdk,
        options: DiscoveryOptions,
        inbox: impl FnOnce() -> Result<Inbox>,
    ) -> Result<()> {
        let result = self.discover(&mut sdk, options, inbox).await;
        sdk.stop_discovery().await.map_err(err)?;
        if !self.cleanup_ok {
            return Err("请检查网络是否恢复".into());
        }
        result
    }
    async fn discover(
        &mut self,
        sdk: &mut PeerSdk,
        options: DiscoveryOptions,
        inbox: impl FnOnce() -> Result<Inbox>,
    ) -> Result<()> {
        let (ui, runtime, foreground) = (self.ui, self.runtime, self.foreground);
        let mut picker = sdk.discover_with_options(options).await.map_err(err)?;
        let mut seen = BTreeMap::new();
        let mut aliases = BTreeMap::new();
        rows(&mut ui.lock().unwrap(), runtime, &seen);
        let mut retry_until = None;
        let mut refreshed = Instant::now();
        let (device, sending) = loop {
            if refreshed.elapsed() > Duration::from_secs(1) {
                rows(&mut ui.lock().unwrap(), runtime, &seen);
                refreshed = Instant::now();
            }
            // A close-to-tray visibility change must not discard a queued send.
            let restart = {
                let m = ui.lock().unwrap();
                m.cancel || (m.restart && !matches!(m.request, Some((_, true))))
            };
            if restart {
                return picker.stop().await.map_err(err);
            }
            match tokio::time::timeout(Duration::from_millis(100), picker.next_event()).await {
                Ok(Ok(event)) => {
                    match event {
                        DiscoveryEvent::Upsert(d) => {
                            #[cfg(test)]
                            if !seen.contains_key(&d.id()) {
                                eprintln!(
                                    "scan lan={} ble={} incoming={}",
                                    d.has_lan(),
                                    d.has_ble(),
                                    d.incoming()
                                );
                            }
                            seen.insert(d.id(), d);
                        }
                        DiscoveryEvent::Removed(k) => {
                            seen.remove(&k);
                        }
                        DiscoveryEvent::Merged { from, into } => {
                            if let Some(d) = seen.remove(&from) {
                                aliases.insert(key(&d), into);
                            }
                            for row in aliases.values_mut() {
                                if *row == from {
                                    *row = into
                                }
                            }
                        }
                    }
                    rows(&mut ui.lock().unwrap(), runtime, &seen);
                }
                Ok(Err(Error::Timeout)) => return Ok(()),
                Ok(Err(e)) => return Err(err(e)),
                Err(_) => {}
            }
            let requested = ui.lock().unwrap().request.take();
            if let Some((id, sending)) = requested {
                let Some(d) = seen
                    .values()
                    .find(|d| key(d) == id)
                    .or_else(|| aliases.get(&id).and_then(|row| seen.get(row)))
                    .copied()
                else {
                    if !sending
                        || Instant::now()
                            >= *retry_until
                                .get_or_insert_with(|| Instant::now() + Duration::from_secs(8))
                    {
                        return Err("设备已离线".into());
                    }
                    ui.lock().unwrap().request = Some((id, sending));
                    continue;
                };
                if sending != matches!(d.authentication(), D1Authentication::Resume(_)) {
                    return Err("请重新选择设备".into());
                }
                break (d, sending);
            }
            if let Some(d) = seen
                .values()
                .find(|d| {
                    d.incoming()
                        && matches!(
                            d.authentication(),
                            D1Authentication::Resume(_) | D1Authentication::Pair
                        )
                })
                .copied()
            {
                if matches!(d.authentication(), D1Authentication::Pair) {
                    ui.lock().unwrap().error = None;
                    if !foreground || !ui.lock().unwrap().foreground {
                        return picker.stop().await.map_err(err);
                    }
                    let name = d.display_name().unwrap_or("附近设备");
                    let answer = question(
                        ui,
                        json!({"kind":"confirm","message":format!("与 {name} 配对？")}),
                        Instant::now() + Duration::from_secs(45),
                        &|| false,
                    )
                    .map_err(err)?;
                    if answer != "yes" {
                        return picker.stop().await.map_err(err);
                    }
                }
                break (d, false);
            }
        };
        {
            let mut m = ui.lock().unwrap();
            m.busy = true;
            m.stage = "正在连接";
        }
        #[cfg(test)]
        eprintln!("selected lan={} ble={}", device.has_lan(), device.has_ble());
        let link = tokio::select! {
            link=picker.connect(device)=>link.map_err(|_e|{#[cfg(test)] eprintln!("connect failure {}",_e); "连接未成功，请重新选择设备"})?,
            _=async {
                loop {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    let m=ui.lock().unwrap();
                    if m.cancel || (!m.foreground && matches!(device.authentication(),D1Authentication::Pair)) {break}
                }
            }=>return Ok(()),
        };
        self.established = true;
        #[cfg(test)]
        eprintln!("path={:?}", link.info().path);
        ui.lock().unwrap().stage = "正在验证设备";
        let pin = link.info().peer_id;
        let id = hex::encode(pin);
        let transfer: Result<()> = async {
            if matches!(device.authentication(),D1Authentication::Resume(expected) if expected!=pin)
                || !runtime.is_pinned(pin)
            {
                return Err("设备身份已变更".into());
            }
            {
                let mut m = ui.lock().unwrap();
                m.prompt = None;
                if m.cancel {
                    return Ok(());
                }
            }
            let inbox = inbox()?;
            let config = Config {
                platform: std::env::consts::OS.into(),
                network: "auto".into(),
                central: link.info().role == BleRole::Central,
                nonce: [0; 4],
                remote: None,
                inbox: inbox.staging,
                kindle: false,
                disrupted: inbox.disrupted,
            };
            let peer = link.peer().clone();
            let mut session = match inbox.destination {
                Some(d) => Session::start_with_destination(peer, config, d).await,
                None => Session::start(peer, config).await,
            }
            .map_err(|_| "请检查对方的 Mercury 版本")?;
            let peer = {
                let mut m = ui.lock().unwrap();
                let pref = m.preferences.entry(id.clone()).or_default();
                pref.platform = session.remote().into();
                if let Some(n) = device
                    .display_name()
                    .filter(|n| device.has_lan() || !pref.broadcast.starts_with(n))
                {
                    pref.broadcast = n.into();
                }
                let label = if pref.broadcast.is_empty() {
                    pref.platform.clone()
                } else {
                    pref.broadcast.clone()
                };
                m.persist_prefs()?;
                rows(&mut m, runtime, &BTreeMap::new());
                if let Some(p) = m.peers.iter_mut().find(|p| p["id"] == id) {
                    p["online"] = true.into();
                }
                m.stage = "正在准备文件";
                m.busy = sending;
                label
            };
            let outcome = exchange(ui, &id, &peer, &mut session, sending).await;
            ui.lock()
                .unwrap()
                .last_seen
                .insert(id.clone(), Instant::now());
            session.shutdown().await;
            outcome
        }
        .await;
        self.cleanup_ok = link.shutdown().await.is_ok();
        transfer
    }
}

fn start(m: &mut Model, s: &Session, peer: &str) -> Result<Vec<Item>> {
    let files = m.draft.files.clone();
    if files.is_empty() {
        return Err("请先选择文件".into());
    }
    if let Some(item) = files.iter().find(|i| i.missing()) {
        return Err(format!("请重新选择 {}", item.name));
    }
    if s.remote() == "kindle" {
        for item in &files {
            if item.size == 0
                || item.size > demo_core::book::KINDLE_LIMIT
                || demo_core::book::kind(&item.name).is_err()
            {
                return Err(format!("Kindle 无法接收 {}", item.name));
            }
        }
    }
    m.busy = true;
    m.active = Some(
        json!({"name":files[0].name,"size":files[0].size,"bytes":0,"peer":peer,"incoming":false,"phase":"preparing","index":1,"count":files.len()}),
    );
    s.command(Command::Batch(
        files.iter().map(|i| i.path.clone()).collect(),
    ))
    .map_err(err)?;
    Ok(files)
}

fn preview(names: &[String]) -> String {
    let mut sample = names[..names.len().min(4)].join("\n");
    if names.len() > 4 {
        sample.push_str("\n…")
    }
    sample
}

async fn exchange(ui: &Shared, id: &str, peer: &str, s: &mut Session, sending: bool) -> Result<()> {
    let mut files = if sending {
        start(&mut ui.lock().unwrap(), s, peer)?
    } else {
        vec![]
    };
    let mut sent = 0;
    let mut decision = None;
    let mut received = 0;
    let mut count = 1;
    let mut idle = Instant::now();
    let mut cancelling = None;
    loop {
        {
            let mut m = ui.lock().unwrap();
            if m.cancel {
                if !m.busy {
                    return Ok(());
                }
                if cancelling.is_none() {
                    s.command(Command::Cancel).map_err(err)?;
                    cancelling = Some(Instant::now());
                    m.response = None;
                    m.prompt = None;
                }
                if cancelling.is_some_and(|t| t.elapsed() > Duration::from_secs(7)) {
                    return Ok(());
                }
            }
            if m.busy || m.prompt.is_some() || m.request.is_some() {
                idle = Instant::now();
            } else if idle.elapsed() >= Duration::from_secs(6) {
                return Ok(());
            }
            // A visibility change must leave the receiver available for
            // the sender's final file.status poll, even after publication.
            if m.restart && !m.busy && received == 0 {
                return Ok(());
            }
            if let Some((target, true)) = m.request.take() {
                if target != id {
                    return Err("设备已离线".into());
                }
                files = start(&mut m, s, peer)?;
                sent = 0;
            }
            if decision.is_some()
                && let Some(v) = m.response.take()
            {
                let token = decision.take().unwrap();
                s.command(if v == "yes" {
                    Command::Accept(token)
                } else {
                    Command::Reject(token)
                })
                .map_err(err)?;
            }
        }
        let update = match tokio::time::timeout(Duration::from_millis(90), s.next()).await {
            Ok(u) => u,
            Err(_) => continue,
        };
        let mut m = ui.lock().unwrap();
        match update {
            Some(offer @ (Update::Offer(_) | Update::BatchOffer { .. })) => {
                let (o, message, total) = match offer {
                    Update::Offer(o) => {
                        let message = o.name.clone();
                        (o, message, 1)
                    }
                    Update::BatchOffer { summary, names } => {
                        (summary, preview(&names), names.len())
                    }
                    _ => unreachable!(),
                };
                let automatic = m.preferences.get(id).is_some_and(|p| p.automatic);
                if m.busy || (cfg!(target_os = "android") && !m.foreground && !automatic) {
                    s.command(Command::Reject(o.id)).map_err(err)?;
                    continue;
                }
                m.busy = true;
                m.error = None;
                received = 0;
                count = total;
                m.active = Some(
                    json!({"name":o.name,"bytes":0,"size":o.size,"peer":peer,"index":1,"count":count,"incoming":true}),
                );
                if automatic {
                    s.command(Command::Accept(o.id)).map_err(err)?;
                } else {
                    decision = Some(o.id);
                    m.ask(json!({"kind":"receive","peer":peer,"message":message,"size":o.size,"count":count}));
                }
            }
            Some(Update::Waiting) => {
                if let Some(a) = &mut m.active {
                    a["phase"] = "waiting".into();
                }
            }
            Some(Update::Receiving(o)) => {
                m.active = Some(
                    json!({"name":o.name,"bytes":0,"size":o.size,"peer":peer,"index":received+1,"count":count,"incoming":true}),
                );
            }
            Some(Update::Progress { bytes, size, .. }) => {
                if let Some(a) = &mut m.active {
                    if a["bytes"].as_u64().unwrap_or(0) > bytes {
                        continue;
                    }
                    a["phase"] = if bytes == size {
                        "verifying"
                    } else if a["incoming"] == true {
                        "receiving"
                    } else {
                        "sending"
                    }
                    .into();
                    a["bytes"] = bytes.into();
                    a["size"] = size.into();
                }
            }
            Some(Update::Sent(_)) => {
                let item = files.get(sent).ok_or("文件清单已失效")?;
                m.remove(&item.id)?;
                m.history(&item.name, item.size, peer, false, "已发送");
                sent += 1;
                m.active = files.get(sent).map(|f| {
                    json!({"name":f.name,"size":f.size,"bytes":0,"peer":peer,
                        "incoming":false,"index":sent+1,"count":files.len()})
                });
                m.busy = m.active.is_some();
            }
            Some(Update::Published(p)) => {
                m.published(p, peer);
                received += 1;
                m.active = None;
                m.busy = received < count;
            }
            #[cfg(target_os = "android")]
            Some(Update::Saved(_)) => return Err("收件位置不可用".into()),
            #[cfg(windows)]
            Some(Update::Saved(path)) => {
                m.saved(&path, peer, received == 0);
                received += 1;
                m.active = None;
                m.busy = received < count;
            }
            Some(Update::TransferError(e) | Update::Error(e)) => {
                if let Some(a) = m.active.take() {
                    m.history(
                        a["name"].as_str().unwrap_or_default(),
                        a["size"].as_u64().unwrap_or(0),
                        peer,
                        a["incoming"] == true,
                        match e.as_str() {
                            "rejected" => "已拒绝",
                            "cancelled" => "已取消",
                            _ => "未完成",
                        },
                    );
                }
                // The incoming RPC still needs this session to deliver its reply.
                if e == "rejected" {
                    if !files.is_empty() && sent < files.len() {
                        m.error = Some("对方已拒绝".into())
                    }
                    m.busy = false;
                    m.prompt = None;
                    decision = None;
                    files.clear();
                    continue;
                }
                return Err(match e.as_str() {
                    "unsupported_file_type" => "文件格式不受支持",
                    "no_space" => "空间不足",
                    "too_large" => "文件或清单过大",
                    "expired" => "请求已过期",
                    "cancelled" => "已取消",
                    "mismatch" => "文件清单不匹配",
                    _ => "连接已中断",
                }
                .into());
            }
            Some(Update::Closed) | None => {
                return if m.busy {
                    Err("连接中断，未完成的文件已保留".into())
                } else {
                    Ok(())
                };
            }
        }
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
