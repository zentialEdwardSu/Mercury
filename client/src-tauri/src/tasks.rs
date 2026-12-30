//! One discovery attempt, a FIFO of immutable selections, and two independent
//! operations per live peer. All transitions run under the host mutex.
use super::*;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Operation {
    pub stage: &'static str,
    pub request: Option<(String, bool)>,
    pub reconnect: Option<worker::Reconnect>,
    pub cancel: bool,
    pub busy: bool,
    pub closing: bool,
    pub operation_id: String,
    pub prompt_generation: u64,
    pub prompt: Option<Value>,
    pub response: Option<String>,
    pub active: Option<Value>,
    pub target: String,
    pub invite: bool,
    pub initiated: bool,
    pub waiting_direct: bool,
    pub invite_name: String,
    pub temporary: bool,
    pub selection: Vec<Item>,
    pub receipts: Vec<Value>,
    pub total: usize,
    pub size: u64,
    pub manifest: Vec<String>,
    pub paused: bool,
    pub pause_change: Option<bool>,
    pub expires: Option<Instant>,
    pub ready: Option<Instant>,
    pub problem: Option<String>,
    pub wire_id: Option<String>,
}

impl Operation {
    fn mi_active(&self) -> bool {
        self.target.starts_with("mi:") && self.stage != "queued"
    }
    pub fn idle() -> Self {
        Self {
            stage: "discovering",
            operation_id: id(),
            ..Self::default()
        }
    }
    pub fn task(&self) -> Value {
        let mut active = self.active.clone();
        if let Some(a) = active.as_mut() {
            if self.paused {
                a["phase"] = "paused".into();
            }
            if self.problem.is_some() {
                a["phase"] = "failed".into();
            }
            if self.stage == "queued" {
                a["phase"] = "queued".into();
            }
            if let Some(path) = a["name"].as_str().filter(|s| !s.starts_with("/batch/")) {
                a["name"] = path
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned()
                    .into();
            }
            if self.total > 0 {
                a["size"] = self.size.into();
                a["count"] = self.total.into();
                if !self.mi_active() || a["incoming"] == true {
                    a["index"] = (self.receipts.len() + 1).min(self.total).into();
                }
                let done = self
                    .receipts
                    .iter()
                    .filter_map(|v| v["size"].as_u64())
                    .sum::<u64>();
                a["bytes"] = (done
                    .saturating_add(a["bytes"].as_u64().unwrap_or_default())
                    .min(self.size))
                .into();
            }
        }
        let can_cancel = self.busy && !self.cancel && !self.closing && !self.mi_active();
        let stream = matches!(
            active.as_ref().and_then(|v| v["phase"].as_str()),
            Some("sending" | "receiving")
        );
        json!({"kind":"running","id":self.operation_id,"stage":self.stage,"active":active,
            "canCancel":can_cancel,"canPause":can_cancel && stream && !self.paused,
            "canResume":can_cancel && self.paused,"canRetry":self.problem.is_some() && self.reconnect.is_some(),
            "error":self.problem})
    }
    pub fn expired(&self) -> bool {
        self.expires.is_some_and(|at| at <= Instant::now())
    }
    pub fn ready(&self) -> bool {
        self.problem.is_none() && self.ready.is_none_or(|t| t <= Instant::now()) && !self.expired()
    }
}

pub(super) type LanUpdate = (
    Arc<dyn peer_platform::LocalInterfaceLease>,
    u8,
    Option<Box<dyn std::any::Any + Send>>,
);

pub(super) struct Live {
    pub name: String,
    pub temporary: bool,
    pub direct: bool,
    pub end: bool,
    pub route: peer_runtime::PathKind,
    pub carrier: peer_runtime::Carrier,
    pub upgrade_candidates: Vec<peer_runtime::LinkSelection>,
    pub upgrade_tx: Option<tokio::sync::mpsc::Sender<peer_runtime::LinkSelection>>,
    pub lan_tx: Option<tokio::sync::mpsc::Sender<LanUpdate>>,
}

impl std::ops::Deref for Model {
    type Target = Operation;
    fn deref(&self) -> &Self::Target {
        &self.current
    }
}
impl std::ops::DerefMut for Model {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.current
    }
}

// Mount just one operation while applying a synchronous state-machine event.
// No guard is held across an await. Shared storage, history and queues never
// move and each direction retains its own prompt, cancellation and receipts.
pub(super) struct Scope<'a> {
    model: std::sync::MutexGuard<'a, Model>,
    key: Option<&'a str>,
}
impl<'a> Scope<'a> {
    pub fn lock(ui: &'a Shared, key: Option<&'a str>) -> Self {
        let mut model = ui.lock().unwrap();
        if let Some(key) = key {
            model.swap_operation(key);
        }
        Self { model, key }
    }
}
impl std::ops::Deref for Scope<'_> {
    type Target = Model;
    fn deref(&self) -> &Model {
        &self.model
    }
}
impl std::ops::DerefMut for Scope<'_> {
    fn deref_mut(&mut self) -> &mut Model {
        &mut self.model
    }
}
impl Drop for Scope<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key {
            self.model.swap_operation(key);
        }
    }
}

impl Model {
    pub(super) fn swap_operation(&mut self, key: &str) {
        std::mem::swap(
            &mut self.current,
            self.jobs.get_mut(key).expect("attached peer"),
        );
    }
    pub fn working(&self) -> bool {
        self.busy
            || !self.queue.is_empty()
            || self.live.values().any(|l| l.temporary || l.direct)
            || self.jobs.values().any(|op| op.busy)
    }
    pub fn pending_prompt(&self) -> Option<&Value> {
        self.current
            .prompt
            .as_ref()
            .or_else(|| self.jobs.values().find_map(|o| o.prompt.as_ref()))
    }
    pub fn operations(&self) -> impl Iterator<Item = &Operation> {
        std::iter::once(&self.current)
            .chain(self.jobs.values())
            .chain(self.queue.iter())
    }
    pub fn conflicts(&self) -> bool {
        self.live.values().any(|l| l.temporary || l.direct) || self.jobs.values().any(|o| o.busy)
    }
    // Even if discovery reported a LAN route, the SDK might later need a
    // radio handoff. Never let an automatic LAN recovery switch networks.
    pub fn allow_direct(&mut self) -> bool {
        if !self.can_cancel()
            || self.current.expired()
            || self.reconnect.as_ref().is_some_and(|r| !r.manual)
        {
            return false;
        }
        if self.conflicts() {
            self.waiting_direct = self.initiated;
            return false;
        }
        true
    }
    pub fn defer_direct(&mut self) {
        let mut op = std::mem::replace(&mut self.current, Operation::idle());
        op.stage = "queued";
        op.waiting_direct = true;
        op.closing = false;
        op.prompt = None;
        op.response = None;
        op.request = Some((
            op.target.clone(),
            !op.selection.is_empty() || op.reconnect.is_some(),
        ));
        self.queue.push_front(op);
        self.notify_view();
        self.wake();
    }
    pub fn reserve(&mut self, target: &str, sending: bool, invite: bool) -> Result<()> {
        #[cfg(windows)]
        let mi = self.mi.row(target);
        #[cfg(not(windows))]
        let mi: Option<Value> = None;
        let peer = self
            .peers
            .iter()
            .find(|v| v["id"] == target)
            .or(mi.as_ref())
            .ok_or("select_online")?;
        if mi.is_some() && (!sending || invite) {
            return Err("request_invalid".into());
        }
        if peer["forgetPending"] == true {
            return Err("forget_pending".into());
        }
        if peer["online"] != true
            || (sending && mi.is_none() && peer["paired"] != true && peer["temporary"] != true)
            || (!sending && !invite && peer["paired"] == true)
        {
            return Err("select_online".into());
        }
        if invite && (peer["kindle"] == true || peer["temporary"] == true) {
            return Err("request_invalid".into());
        }
        let mut op = Operation {
            target: target.into(),
            // The Lyra worker consumes its own queue entries. Only a V5
            // operation may enter the peer-connection discovery scheduler.
            request: mi.is_none().then(|| (target.into(), sending)),
            invite,
            initiated: true,
            busy: true,
            stage: "queued",
            temporary: peer["temporary"] == true,
            ..Operation::idle()
        };
        if sending {
            if self.draft.files.is_empty() {
                return Err("select_files".into());
            }
            if mi.is_some() && self.draft.files.iter().any(|f| f.name.contains('/')) {
                return Err("mi_files_only".into());
            }
            if let Some(f) = self.draft.files.iter().find(|f| f.missing()) {
                self.journal.note(Code::SourceMissing);
                return Err(format!("reselect:{}", f.name));
            }
            op.selection = self.draft.files.clone();
            op.total = op.selection.len();
            op.size = op
                .selection
                .iter()
                .try_fold(0u64, |n, f| n.checked_add(f.size))
                .ok_or("too_large")?;
            op.active = Some(
                json!({"name":op.selection[0].display_name(),"peer":peer["name"],
                "bytes":0,"size":op.size,"incoming":false,"phase":"queued","index":1,"count":op.total}),
            );
        }
        self.queue.push_back(op);
        self.error = None;
        self.schedule();
        self.wake();
        Ok(())
    }
    pub fn schedule(&mut self) {
        let mut seen = std::collections::BTreeSet::new();
        let mut i = 0;
        while i < self.queue.len() {
            let op = &self.queue[i];
            if op.request.is_none() || !seen.insert(op.target.clone()) || !op.ready() {
                i += 1;
                continue;
            }
            if let Some(session) = self.live.get(&op.target) {
                let key = format!("out/{}", op.target);
                // A normal idle connection is draining the last receipt. The
                // other side can retire it while we hash a new selection. Only
                // a temporary session or an active reverse transfer keeps both
                // endpoints alive. Otherwise wait for a fresh handshake.
                let reusable = session.temporary
                    || self
                        .jobs
                        .get(&format!("in/{}", op.target))
                        .is_some_and(|j| j.busy && !j.cancel && !j.closing && j.active.is_some());
                if !session.end
                    && reusable
                    && op.request.as_ref().is_some_and(|r| r.1)
                    && op.reconnect.is_none()
                    && let Some(slot) = self.jobs.get_mut(&key)
                    && !slot.busy
                {
                    let mut job = self.queue.remove(i).unwrap();
                    job.stage = "preparing";
                    job.temporary = session.temporary;
                    *slot = job;
                    self.wake();
                    continue;
                }
            } else if !self.busy
                && !self.cancel
                && !self.closing
                && !self.installing
                && !self.stopping
                && !op.temporary
                && (!self.conflicts()
                    || (!op.waiting_direct && self.lan_peers.contains(&op.target)))
            {
                let mut job = self.queue.remove(i).unwrap();
                job.waiting_direct = false;
                job.stage = if job.invite {
                    "inviting"
                } else {
                    "discovering"
                };
                self.current = job;
                self.journal.begin();
                self.journal
                    .note(if self.request.as_ref().is_some_and(|r| r.1) {
                        Code::Send
                    } else {
                        Code::Pair
                    });
                self.notify_view();
                self.wake();
                continue;
            }
            i += 1;
        }
    }
    pub fn partial(&mut self, mut job: Operation) {
        if job.receipts.is_empty() {
            return;
        }
        let first = &job.receipts[0];
        self.completions
            .push(json!({"id":job.operation_id,"name":first["name"],
            "peer":first["peer"],"incoming":first["incoming"],"total":job.total,
            "files":std::mem::take(&mut job.receipts)}));
    }
    pub fn retire_expired(&mut self) {
        let mut i = 0;
        while i < self.queue.len() {
            if self.queue[i].expired() {
                let job = self.queue.remove(i).unwrap();
                self.partial(job);
                self.error = Some("no_resume".into());
                self.notify_view();
            } else {
                i += 1;
            }
        }
        if self.current.expired() && self.busy && !self.cancel {
            self.cancel = true;
            self.error = Some("no_resume".into());
            self.wake();
        }
    }
    pub fn task_action(&mut self, action: &str, target: &str) -> Result<()> {
        if action == "cancel" {
            self.failures.retain(|f| f["id"] != target);
        }
        if let Some(i) = self.queue.iter().position(|j| j.operation_id == target) {
            if action == "cancel" {
                let job = self.queue.remove(i).unwrap();
                if let Some(wire) = &job.wire_id
                    && let Ok(pin) = hex::decode(&job.target)
                    && let Ok(pin) = pin.try_into()
                {
                    self.recovery.discard(pin, wire);
                }
                self.partial(job);
            } else if action == "retry"
                && self.queue[i].reconnect.is_some()
                && !self.queue[i].expired()
            {
                let j = &mut self.queue[i];
                j.problem = None;
                j.stage = "queued";
                j.ready = Some(Instant::now());
            } else {
                return Err("request_invalid".into());
            }
            self.schedule();
            self.wake();
            return Ok(());
        }
        let op = std::iter::once(&mut self.current)
            .chain(self.jobs.values_mut())
            .find(|j| j.operation_id == target);
        let Some(op) = op else { return Ok(()) };
        if op.mi_active() {
            return Err("request_invalid".into());
        }
        if !op.busy || op.cancel || op.closing {
            return Ok(());
        }
        match action {
            "pause" | "resume"
                if op.active.as_ref().is_some_and(|a| {
                    matches!(a["phase"].as_str(), Some("sending" | "receiving"))
                }) =>
            {
                op.paused = action == "pause";
                op.pause_change = Some(op.paused);
            }
            "cancel" => {
                op.cancel = true;
                op.prompt = None;
                op.response = Some("no".into());
                op.request = None;
                self.journal.note(Code::Cancel);
            }
            _ => return Err("request_invalid".into()),
        }
        self.wake();
        Ok(())
    }
    pub fn retry_job(&mut self, mut job: Operation, direct: bool) {
        let Some(retry) = job.reconnect.as_mut() else {
            return;
        };
        retry.manual = direct || retry.attempts >= 3;
        let attempt = retry.attempts;
        retry.attempts = attempt.saturating_add(1);
        job.expires
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(300));
        job.stage = if direct || attempt >= 3 {
            "failed"
        } else {
            "reconnecting"
        };
        job.busy = true;
        job.closing = false;
        job.paused = false;
        job.request = Some((job.target.clone(), true));
        job.prompt = None;
        if direct || attempt >= 3 {
            job.problem = Some("await_reconnect".into());
        } else {
            job.ready = Some(Instant::now() + Duration::from_secs(1 << attempt));
        }
        self.queue.push_front(job);
        self.wake();
        self.notify_view();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn aggregate_bytes_and_partial_gallery_use_only_saved_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = Model::load(dir.path()).unwrap();
        let mut op = Operation {
            stage: "failed",
            busy: true,
            problem: Some("await_reconnect".into()),
            total: 3,
            size: 100,
            active: Some(json!({"name":"third.jpg","bytes":20,"size":70,"incoming":true})),
            expires: Some(Instant::now() + Duration::from_secs(300)),
            ..Operation::idle()
        };
        for (id, size) in [("left", 10), ("right", 20)] {
            op.receipts
                .push(json!({"id":id,"size":size,"incoming":true,"name":"pic.png","peer":"Phone"}));
        }
        m.queue.push_back(op);
        m.retire_expired();
        let view = m.snapshot();
        assert_eq!(view["tasks"][0]["active"]["bytes"], 50);
        assert_eq!(view["tasks"][0]["active"]["size"], 100);
        assert_eq!(view["tasks"][0]["active"]["phase"], "failed");
        assert_eq!(view["completions"], json!([]));
        m.queue[0].expires = Some(Instant::now());
        m.retire_expired();
        let view = m.snapshot();
        assert_eq!(view["tasks"], json!([]));
        let panel = &view["completions"][0];
        assert_eq!(panel["total"], 3);
        assert_eq!(panel["files"].as_array().unwrap().len(), 2);
        assert_eq!(panel["files"][1]["id"], "right");
    }
}
