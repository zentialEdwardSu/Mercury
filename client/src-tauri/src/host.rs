//! Shared Tauri model. Only metadata and opaque IDs reach the WebView.
#[cfg(target_os = "android")]
#[path = "android/mod.rs"]
pub(crate) mod android;
#[cfg(windows)]
#[path = "desktop/mod.rs"]
pub(crate) mod desktop;
#[cfg(any(target_os = "android", test))]
#[path = "outbox.rs"]
mod outbox;
#[path = "worker.rs"]
mod worker;
use peer_runtime::PeerRuntime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(target_os = "android")]
use android::Storage;
#[cfg(windows)]
use desktop::Storage;

type Shared = Arc<Mutex<Model>>;

/// One model and one authenticated peer runtime per application process.
struct Host {
    state: Storage,
    shared: Shared,
    runtime: PeerRuntime,
}
impl Host {
    fn spawn(
        &self,
        run: impl FnOnce(Shared, PeerRuntime) + Send + 'static,
    ) -> io::Result<std::thread::JoinHandle<()>> {
        let ui = self.shared.clone();
        let runtime = self.runtime.clone();
        std::thread::Builder::new()
            .name("mercury-peer".into())
            .spawn(move || run(ui, runtime))
    }
    fn action(&self, action: &str, data: Value) -> Result<Value> {
        let mut model = self.shared.lock().unwrap();
        model.act(action, data, &self.runtime)?;
        Ok(model.snapshot())
    }
}

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!(
        "{:x}-{}",
        millis(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}
#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
struct Preference {
    broadcast: String,
    automatic: bool,
    platform: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Item {
    id: String,
    path: PathBuf,
    name: String,
    size: u64,
    modified: u64,
}
impl Item {
    fn new(path: PathBuf) -> Result<Self> {
        let meta = path.metadata().map_err(err)?;
        if !meta.is_file() || !path.is_absolute() {
            return Err("请选择本地文件".into());
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("文件名无效")?
            .to_owned();
        Ok(Self {
            id: id(),
            path,
            name,
            size: meta.len(),
            modified: modified(&meta),
        })
    }
    fn missing(&self) -> bool {
        self.path.metadata().map_or(true, |m| {
            !m.is_file() || m.len() != self.size || modified(&m) != self.modified
        })
    }
}
fn modified(m: &fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |v| v.as_millis() as u64)
}
#[derive(Default, Serialize, Deserialize, Clone)]
struct Draft {
    name: String,
    files: Vec<Item>,
}
fn read<T: serde::de::DeserializeOwned + Default>(path: PathBuf) -> io::Result<T> {
    match fs::read(path) {
        Ok(b) => Ok(serde_json::from_slice(&b)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}
fn save(path: PathBuf, data: &impl Serialize) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(err)?;
    serde_json::to_writer(&mut tmp, data).map_err(err)?;
    tmp.as_file().sync_all().map_err(err)?;
    tmp.persist(path).map_err(err)?;
    Ok(())
}
fn valid(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 48 && !name.chars().any(demo_core::book::invisible)
}
struct Model {
    root: PathBuf,
    draft: Draft,
    preferences: BTreeMap<String, Preference>,
    history: Vec<Value>,
    #[cfg(windows)]
    open_after: bool,
    stage: &'static str,
    last_seen: BTreeMap<String, std::time::Instant>,
    peers: Vec<Value>,
    stopping: bool,
    foreground: bool,
    #[cfg(windows)]
    in_tray: bool,
    #[cfg(windows)]
    attention: Option<tauri::AppHandle>,
    restart: bool,
    request: Option<(String, bool)>,
    cancel: bool,
    busy: bool,
    prompt_generation: u64,
    prompt: Option<Value>,
    response: Option<String>,
    active: Option<Value>,
    error: Option<String>,
}
impl Model {
    #[cfg(windows)]
    fn load(root: &Path) -> io::Result<Self> {
        Self::load_named(
            root,
            std::env::var("COMPUTERNAME")
                .ok()
                .filter(|s| valid(s))
                .unwrap_or_else(|| "Windows".into()),
        )
    }
    fn load_named(root: &Path, fallback: String) -> io::Result<Self> {
        let mut draft: Draft = read(root.join("mercury-draft.json"))?;
        if !valid(&draft.name) {
            draft.name = fallback;
            save(root.join("mercury-draft.json"), &draft).map_err(io::Error::other)?;
        }
        let history=fs::read_to_string(root.join("mercury-history.jsonl")).unwrap_or_default().lines().rev()
            .filter_map(|line|serde_json::from_str::<Value>(line).ok()).map(|v|{
                if v.get("incoming").is_some(){return v}
                let incoming=v["direction"]=="Received";
                let status=match v["result"].as_str(){Some("Saved") if incoming=>"已接收",Some("Saved")=>"已发送",Some("Rejected")=>"已拒绝",_=>"未完成"};
                json!({"id":id(),"name":v["name"],"size":v["size"],"peer":v["remote"],"incoming":incoming,
                      "time":v["time"].as_u64().unwrap_or(0)*1000,"status":status})
            }).collect();
        Ok(Self {
            root: root.into(),
            draft,
            history,
            preferences: read(root.join("mercury-devices.json"))?,
            stopping: false,
            foreground: true,
            #[cfg(windows)]
            in_tray: false,
            #[cfg(windows)]
            attention: None,
            #[cfg(windows)]
            open_after: read(root.join("mercury-open-folder.json"))?,
            stage: "正在查找设备",
            last_seen: BTreeMap::new(),
            peers: vec![],
            restart: false,
            request: None,
            cancel: false,
            busy: false,
            prompt_generation: 0,
            prompt: None,
            response: None,
            active: None,
            error: None,
        })
    }
    fn persist_prefs(&self) -> Result<()> {
        save(self.root.join("mercury-devices.json"), &self.preferences)
    }
    fn draft(&mut self, change: impl FnOnce(&mut Draft)) -> Result<()> {
        let mut draft = self.draft.clone();
        change(&mut draft);
        // Android's durable queue is the private outbox itself, including
        // files staged by earlier releases. Never restore paths from JSON.
        #[cfg(target_os = "android")]
        if self.draft.name != draft.name {
            save(
                self.root.join("mercury-draft.json"),
                &Draft {
                    name: draft.name.clone(),
                    files: vec![],
                },
            )?;
        }
        #[cfg(windows)]
        save(self.root.join("mercury-draft.json"), &draft)?;
        self.draft = draft;
        Ok(())
    }
    fn history(&mut self, name: &str, size: u64, peer: &str, incoming: bool, status: &str) {
        let value = json!({"id":id(),"time":millis(),"name":name,"size":size,"peer":peer,"incoming":incoming,"status":status});
        self.append(value);
    }
    fn published(&mut self, p: demo_core::Publication, peer: &str) {
        self.append(json!({"id":id(),"time":millis(),"name":p.name,"size":p.size,
            "peer":peer,"incoming":true,"status":"已接收","uri":p.uri,"deletable":true,"shareable":true}));
    }
    fn mark_deleted(&mut self, target: &str) -> Result<()> {
        let item = self
            .history
            .iter_mut()
            .find(|r| r["id"] == target && r["incoming"] == true)
            .ok_or("收件记录不存在")?;
        if let Some(record) = item.as_object_mut() {
            record.remove("uri");
            record.remove("shareable");
        }
        item["deletable"] = false.into();
        item["status"] = "已删除".into();
        self.rewrite_history()
    }
    fn rewrite_history(&self) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(&self.root).map_err(err)?;
        for record in self.history.iter().rev() {
            writeln!(tmp, "{record}").map_err(err)?;
        }
        tmp.as_file().sync_data().map_err(err)?;
        tmp.persist(self.root.join("mercury-history.jsonl"))
            .map_err(err)?;
        Ok(())
    }
    fn append(&mut self, value: Value) {
        let written = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join("mercury-history.jsonl"))
            .and_then(|mut f| {
                writeln!(f, "{value}")?;
                f.sync_data()
            });
        if written.is_err() {
            self.error = Some("无法保存记录".into());
        }
        self.history.insert(0, value);
    }
    fn snapshot(&self) -> Value {
        let files: Vec<_> = self
            .draft
            .files
            .iter()
            .map(|f| json!({"id":f.id,"name":f.name,"size":f.size,"missing":f.missing()}))
            .collect();
        let history: Vec<_> = self
            .history
            .iter()
            .cloned()
            .map(|mut v| {
                if let Some(m) = v.as_object_mut() {
                    m.remove("storedPath");
                    m.remove("stamp");
                    m.remove("uri");
                }
                v
            })
            .collect();
        json!({"stage":self.stage,"android":cfg!(target_os="android"),"name":self.draft.name,"files":files,"peers":self.peers,"history":history,
            "active":self.active,"prompt":self.prompt,"busy":self.busy,"error":self.error})
    }
    fn set_foreground(&mut self, visible: bool) {
        // WebView visibility events may arrive after WM_CLOSE.
        #[cfg(windows)]
        let foreground = visible && !self.in_tray;
        #[cfg(target_os = "android")]
        let foreground = visible;
        if self.foreground != foreground {
            self.foreground = foreground;
            #[cfg(target_os = "android")]
            if !foreground && let Some(prompt) = self.prompt.take() {
                if prompt["kind"] == "code" {
                    self.cancel = true
                }
                self.response = Some("no".into());
            }
            self.restart = true;
        }
    }
    #[cfg(windows)]
    fn set_tray(&mut self, hidden: bool) {
        self.in_tray = hidden;
        self.set_foreground(!hidden);
    }
    fn ask(&mut self, mut p: Value) {
        self.prompt_generation += 1;
        p["id"] = id().into();
        self.response = None;
        #[cfg(windows)]
        if self.in_tray
            && let Some(app) = &self.attention
        {
            desktop::tray::pending(app, p["id"].as_str().unwrap().to_owned());
        }
        self.prompt = Some(p);
    }
    #[cfg(windows)]
    fn add(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        let items = paths
            .into_iter()
            .map(Item::new)
            .collect::<Result<Vec<_>>>()?;
        self.draft(|d| {
            for item in items {
                if let Some(old) = d.files.iter_mut().find(|old| old.path == item.path) {
                    *old = item
                } else {
                    d.files.push(item)
                }
            }
        })
    }
    fn remove(&mut self, target: &str) -> Result<()> {
        #[cfg(target_os = "android")]
        if let Some(file) = self.draft.files.iter().find(|f| f.id == target) {
            outbox::remove(&self.root, file)?;
        }
        self.draft(|d| d.files.retain(|f| f.id != target))
    }
    fn act(&mut self, action: &str, data: Value, runtime: &PeerRuntime) -> Result<()> {
        let target = data["id"].as_str().unwrap_or("");
        let value = data["value"].as_bool().unwrap_or(false);
        match action {
            "snapshot" => {}
            "foreground" => self.set_foreground(value),
            #[cfg(windows)]
            "openFolder" | "deleteReceived" => {
                self.received_action(target, action == "deleteReceived")?
            }
            "dismiss" => self.error = None,
            "cancel" => {
                self.cancel = true;
                self.response = Some("no".into());
                self.request = None;
            }
            "respond" => {
                if self.prompt.as_ref().is_none_or(|p| p["id"] != target) {
                    return Err("请求已失效".into());
                }
                self.response = Some(data["value"].as_str().unwrap_or("no").into());
                if self.prompt.as_ref().is_some_and(|p| p["kind"] == "code") {
                    self.cancel = true;
                }
                self.prompt = None;
            }
            "clear" => {
                fs::File::create(self.root.join("mercury-history.jsonl")).map_err(err)?;
                self.history.clear();
            }
            "refresh" => self.restart = true,
            _ if self.busy || self.prompt.is_some() => return Err("请等待当前操作完成".into()),
            "rename" => {
                let name = data["name"].as_str().unwrap_or("").trim();
                if !valid(name) {
                    return Err("名称须为 1–48 个 UTF-8 字节".into());
                }
                self.draft(|d| d.name = name.to_owned())?;
                self.restart = true;
            }
            #[cfg(windows)]
            "add" => self.add(serde_json::from_value(data["paths"].clone()).map_err(err)?)?,
            "remove" => self.remove(target)?,
            "pair" | "send" => {
                let sending = action == "send";
                if !self
                    .peers
                    .iter()
                    .any(|p| p["id"] == target && p["paired"] == sending && p["online"] == true)
                {
                    return Err("设备已离线，请重新选择".into());
                }
                if sending {
                    if self.draft.files.is_empty() {
                        return Err("请先选择文件".into());
                    }
                    if let Some(file) = self.draft.files.iter().find(|f| f.missing()) {
                        return Err(format!("请重新选择 {}", file.name));
                    }
                }
                self.stage = "正在查找设备";
                self.request = Some((target.into(), sending));
                self.busy = true;
                self.cancel = false;
                self.error = None;
            }
            "auto" | "forget" => {
                let mut pin = [0u8; 32];
                hex::decode_to_slice(target, &mut pin).map_err(err)?;
                if !runtime.is_pinned(pin) {
                    return Err("设备未配对".into());
                }
                if action == "forget" {
                    tauri::async_runtime::block_on(runtime.revoke(pin)).map_err(err)?;
                    self.preferences.remove(target);
                    self.peers.retain(|p| p["id"] != target);
                    self.restart = true;
                } else {
                    let before = self.preferences.clone();
                    self.preferences.entry(target.into()).or_default().automatic = value;
                    if let Err(e) = self.persist_prefs() {
                        self.preferences = before;
                        return Err(e);
                    }
                    for p in &mut self.peers {
                        if p["id"] == target {
                            p["auto"] = value.into()
                        }
                    }
                    return Ok(());
                }
                self.persist_prefs()?;
            }
            _ => return Err("不支持的操作".into()),
        }
        Ok(())
    }
}
