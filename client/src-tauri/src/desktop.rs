//! Windows host. The WebView never receives file contents or transport handles.
mod network;
mod state;
pub(crate) mod tray;
mod worker;
use peer_platform_windows::WindowsKeyProtection;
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
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;

type Shared = Arc<Mutex<Model>>;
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
    !name.trim().is_empty()
        && name.len() <= 48
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
struct Model {
    root: PathBuf,
    draft: Draft,
    preferences: BTreeMap<String, Preference>,
    history: Vec<Value>,
    open_after: bool,
    stage: &'static str,
    last_seen: BTreeMap<String, std::time::Instant>,
    peers: Vec<Value>,
    stopping: bool,
    foreground: bool,
    in_tray: bool,
    attention: Option<tauri::AppHandle>,
    restart: bool,
    request: Option<(String, bool)>,
    cancel: bool,
    busy: bool,
    prompt: Option<Value>,
    response: Option<String>,
    active: Option<Value>,
    error: Option<String>,
}
impl Model {
    fn load(root: &Path) -> io::Result<Self> {
        let mut draft: Draft = read(root.join("mercury-draft.json"))?;
        if !valid(&draft.name) {
            draft.name = std::env::var("COMPUTERNAME")
                .ok()
                .filter(|s| valid(s))
                .unwrap_or_else(|| "Windows".into());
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
            in_tray: false,
            attention: None,
            open_after: read(root.join("mercury-open-folder.json"))?,
            stage: "正在查找设备",
            last_seen: BTreeMap::new(),
            peers: vec![],
            restart: false,
            request: None,
            cancel: false,
            busy: false,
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
        save(self.root.join("mercury-draft.json"), &draft)?;
        self.draft = draft;
        Ok(())
    }
    fn history(&mut self, name: &str, size: u64, peer: &str, incoming: bool, status: &str) {
        let value = json!({"id":id(),"time":millis(),"name":name,"size":size,"peer":peer,"incoming":incoming,"status":status});
        self.append(value);
    }
    fn open_parent(path: &Path) -> Result<()> {
        let folder = path
            .parent()
            .filter(|p| p.is_absolute() && p.is_dir())
            .ok_or("文件夹已移动")?;
        std::process::Command::new("explorer.exe")
            .arg(folder)
            .spawn()
            .map_err(err)?;
        Ok(())
    }
    fn stamp(path: &Path) -> Result<String> {
        let meta = path.symlink_metadata().map_err(|_| "文件不存在或已移动")?;
        if !path.is_absolute() || !meta.is_file() {
            return Err("文件已变更".into());
        }
        Ok(format!(
            "{:?}-{:?}-{}",
            meta.created().map_err(err)?,
            meta.modified().map_err(err)?,
            meta.len()
        ))
    }
    fn saved(&mut self, path: &Path, peer: &str, open: bool) {
        let stamp = Self::stamp(path).ok();
        self.append(json!({"id":id(),"time":millis(),"name":path.file_name().unwrap_or_default().to_string_lossy(),
          "size":path.metadata().map_or(0,|m|m.len()),"peer":peer,"incoming":true,"status":"已接收",
          "storedPath":path,"stamp":stamp,"deletable":stamp.is_some(),"folder":true}));
        if open
            && self.open_after
            && let Err(e) = Self::open_parent(path)
        {
            self.error = Some(e);
        }
    }
    fn received_action(&mut self, target: &str, delete: bool) -> Result<()> {
        let item = self
            .history
            .iter_mut()
            .find(|v| v["id"] == target && v["incoming"] == true)
            .ok_or("收件记录不存在")?;
        let path = PathBuf::from(item["storedPath"].as_str().ok_or("没有保存位置")?);
        if !delete {
            return Self::open_parent(&path);
        }
        if item["deletable"] != true
            || item["status"] != "已接收"
            || item["stamp"] != Self::stamp(&path)?
        {
            return Err("文件已变更，未删除".into());
        }
        fs::remove_file(&path).map_err(err)?;
        item["deletable"] = false.into();
        item["status"] = "已删除".into();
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
                }
                v
            })
            .collect();
        json!({"stage":self.stage,"android":false,"name":self.draft.name,"files":files,"peers":self.peers,"history":history,
            "active":self.active,"prompt":self.prompt,"busy":self.busy,"error":self.error})
    }
    fn set_foreground(&mut self, visible: bool) {
        // WebView visibility events may arrive after WM_CLOSE.
        let foreground = visible && !self.in_tray;
        if self.foreground != foreground {
            self.foreground = foreground;
            self.restart = true;
        }
    }
    fn set_tray(&mut self, hidden: bool) {
        self.in_tray = hidden;
        self.set_foreground(!hidden);
    }
    fn ask(&mut self, mut p: Value) {
        p["id"] = id().into();
        self.response = None;
        if self.in_tray
            && let Some(app) = &self.attention
        {
            tray::pending(app, p["id"].as_str().unwrap().to_owned());
        }
        self.prompt = Some(p);
    }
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
    fn act(&mut self, action: &str, data: Value, runtime: &PeerRuntime) -> Result<()> {
        let target = data["id"].as_str().unwrap_or("");
        let value = data["value"].as_bool().unwrap_or(false);
        match action {
            "snapshot" => {}
            "foreground" => self.set_foreground(value),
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
            "add" => self.add(serde_json::from_value(data["paths"].clone()).map_err(err)?)?,
            "remove" => self.draft(|d| d.files.retain(|f| f.id != target))?,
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
fn shutdown(ui: &Shared, thread: std::thread::JoinHandle<()>) {
    {
        let mut m = ui.lock().unwrap();
        m.stopping = true;
        m.attention = None;
        m.cancel = true;
    }
    thread.thread().unpark();
    let _ = thread.join();
}
struct Host {
    state: Arc<state::State>,
    shared: Shared,
    runtime: PeerRuntime,
}
pub fn init(app: &mut tauri::App) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let state = Arc::new(state::State::open(None)?);
    let shared = Arc::new(Mutex::new(Model::load(state.root())?));
    let runtime = PeerRuntime::open_protected(state.runtime(), &WindowsKeyProtection)?;
    app.manage(Host {
        state: state.clone(),
        shared: shared.clone(),
        runtime: runtime.clone(),
    });
    let main = app
        .get_webview_window("main")
        .ok_or_else(|| io::Error::other("主窗口缺失"))?;
    // Limit this to the embedded browser. The native tray menu and text editing
    // shortcuts are independent of the WebView2 page menu.
    main.with_webview(|view| {
        // SAFETY: Tauri runs this callback on the controller's owning UI thread.
        let result = unsafe {
            view.controller()
                .CoreWebView2()
                .and_then(|webview| webview.Settings())
                .and_then(|settings| settings.SetAreDefaultContextMenusEnabled(false))
        };
        if let Err(error) = result {
            eprintln!("无法关闭 WebView2 默认菜单（{error}）");
        }
    })?;
    // If the shell cannot create a tray icon, keep the normal close behavior.
    let tray_ready = tray::install(app).is_ok();
    if tray_ready {
        shared.lock().unwrap().attention = Some(app.handle().clone());
    }
    let window = main.clone();
    let stop = shared.clone();
    let thread = std::thread::Builder::new()
        .name("mercury-peer".into())
        .spawn(move || worker::run(shared, runtime, state))?;
    let handle = Mutex::new(Some(thread));
    main.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event
            && tray_ready
            && window.hide().is_ok()
        {
            api.prevent_close();
            stop.lock().unwrap().set_tray(true);
        } else if matches!(event, tauri::WindowEvent::Destroyed) {
            if let Some(t) = handle.lock().unwrap().take() {
                shutdown(&stop, t)
            }
        }
    });
    Ok(())
}
// Paths come exclusively from the native folder chooser or Known Folders.
pub async fn inbox_preferences(app: tauri::AppHandle, action: String) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<Host>();
        let current = host.state.inbox_override();
        let mut selected = None;
        if action == "pickInbox" {
            let mut picker = app.dialog().file().set_title("选择接收文件夹");
            if let Some(start) = current
                .as_ref()
                .ok()
                .and_then(|v| v.clone())
                .or_else(|| state::default_inbox().ok())
                && start.is_dir()
            {
                picker = picker.set_directory(start);
            }
            selected = picker
                .blocking_pick_folder()
                .map(|file| file.into_path().map_err(err))
                .transpose()?;
        }
        if selected.is_some() || action == "resetInbox" {
            let mut m = host.shared.lock().unwrap();
            if m.busy || m.active.is_some() || m.prompt.is_some() || m.request.is_some() {
                return Err("请在当前传输或配对结束后更改保存位置".into());
            }
            if let Some(path) = selected {
                host.state
                    .set_inbox(&path)
                    .map_err(|_| "该文件夹不可写或不可用，请重新选择")?;
            } else {
                state::default_inbox().map_err(|_| "无法获取系统下载目录")?;
                host.state
                    .reset_inbox()
                    .map_err(|_| "无法恢复默认保存位置")?;
            }
            // Config holds a snapshot of the inbox. Retire any idle session.
            m.restart = true;
        }
        let open_after = {
            let mut m = host.shared.lock().unwrap();
            if matches!(action.as_str(),"enableOpen"|"disableOpen") {
                let value=action=="enableOpen";
                save(m.root.join("mercury-open-folder.json"), &value)?;
                m.open_after=value;
            }
            m.open_after
        };
        let saved = host.state.inbox_override();
        let custom = !matches!(saved, Ok(None));
        let path = match saved {
            Ok(Some(path)) => Some(path),
            Ok(None) => state::default_inbox().ok(),
            Err(_) => None,
        };
        Ok(json!({"inbox":path.map(|p|p.to_string_lossy().into_owned()),"customInbox":custom,"openAfter":open_after}))
    })
    .await
    .map_err(err)?
}

pub async fn mercury(app: tauri::AppHandle, action: String, data: Value) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<Host>();
        if action == "pick" {
            let paths = app
                .dialog()
                .file()
                .blocking_pick_files()
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.into_path().map_err(err))
                .collect::<Result<Vec<_>>>()?;
            let mut m = host.shared.lock().unwrap();
            if m.busy {
                return Err("请等待当前操作完成".into());
            }
            if !paths.is_empty() {
                m.add(paths)?
            }
            Ok(m.snapshot())
        } else {
            let mut m = host.shared.lock().unwrap();
            m.act(&action, data, &host.runtime)?;
            Ok(m.snapshot())
        }
    })
    .await
    .map_err(err)?
}

#[cfg(test)]
mod probe;
#[cfg(test)]
mod tests;
