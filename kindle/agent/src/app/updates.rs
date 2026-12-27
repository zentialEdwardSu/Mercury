//! Only a user action starts a network operation. Recheck the exact release
//! and reader state after confirmation, before relinquishing the service.
use super::{App, HOME, store};
use crate::release::{RELEASES, Release, index};
use serde_json::json;
use std::{future::pending, io, path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, task::JoinHandle, time::timeout};

const KPM: &str = "/var/local/kmc/bin/kpm";
const BRIDGE: &str = "/pdata/.mercury/mercury-ui";
const CURRENT: &str = super::VERSION;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub(super) struct Updates {
    worker: Option<JoinHandle<Result<Checked>>>,
    offered: Option<Release>,
    pub(super) pending: Option<Release>,
}

pub(super) enum Checked {
    Current,
    Offer(Release, String),
    Approved(Release),
}

async fn get(url: &str) -> Result<Vec<u8>> {
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "5",
            "--max-time",
            "30",
            "--",
            url,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "failed")?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .ok_or("failed")?
        .take(65537)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| "failed")?;
    if bytes.len() > 65536 {
        return Err("invalid");
    }
    if !child.wait().await.is_ok_and(|s| s.success()) {
        return Err("failed");
    }
    Ok(bytes)
}

async fn check(approved: Option<Release>) -> Result<Checked> {
    let data = get(&format!("{RELEASES}/latest/download/manifest.v2.json")).await?;
    let current = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|n| n.parse::<u32>().expect("numeric Cargo version"));
    let release = index(&data, current).map_err(|_| "invalid")?;
    if approved.is_some() && release != approved {
        return Err("invalid");
    }
    let Some(release) = release else {
        return Ok(Checked::Current);
    };
    if approved.is_none() {
        let data = get(&format!(
            "{RELEASES}/download/v{}/CHANGELOG.md",
            release.version
        ))
        .await?;
        let notes = release.notes(&data).map_err(|_| "invalid")?;
        return Ok(Checked::Offer(release, notes));
    }
    let ver = Command::new(KPM)
        .arg("version")
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|_| "kpm")?;
    let info = format!(
        "{}\n{}",
        String::from_utf8_lossy(&ver.stdout),
        String::from_utf8_lossy(&ver.stderr)
    );
    if !ver.status.success()
        || !info
            .lines()
            .any(|s| s.trim_end().ends_with("libkpm v0.2.4"))
        || !info
            .lines()
            .any(|s| s.trim_end().ends_with("built for platform: kindlehf"))
    {
        return Err("kpm");
    }
    let status = Command::new(BRIDGE)
        .args(["--kpm-check", CURRENT, &release.version])
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|_| "kpm")?;
    match status.code() {
        Some(0) => Ok(Checked::Approved(release)),
        Some(21) => Err("source"),
        _ => Err("kpm"),
    }
}

impl Updates {
    pub(super) async fn next(&mut self) -> Result<Checked> {
        match &mut self.worker {
            Some(job) => job.await.unwrap_or(Err("failed")),
            None => pending().await,
        }
    }

    pub(super) fn detach(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
        self.offered = None;
    }
}

impl App {
    pub(super) fn update_idle(&self) -> bool {
        (self.radio.idle() || self.radio.scan().is_some())
            && !self.file_busy()
            && !self.tasks.reserved()
            && !self.tasks.choosing_recipient()
            && self.tasks.preview_worker.is_none()
            && self.tasks.active.is_none()
            && self.tasks.send_after_connect.is_none()
            && !Path::new(HOME).join("share.json").exists()
    }

    pub(super) async fn start_update(&mut self, version: Option<String>) -> io::Result<()> {
        if !super::DISTRIBUTION {
            return self.event("update", json!({"state":"dev"})).await;
        }
        if self.updates.worker.is_some() || !self.update_idle() {
            return self.event("update", json!({"state":"busy"})).await;
        }
        let offer = self.updates.offered.take();
        if let Some(v) = &version
            && offer.as_ref().map(|r| &r.version) != Some(v)
        {
            return self.event("update", json!({"state":"invalid"})).await;
        }
        let approved = version.and(offer);
        self.updates.worker = Some(tokio::spawn(async move {
            timeout(Duration::from_secs(75), check(approved))
                .await
                .unwrap_or(Err("failed"))
        }));
        Ok(())
    }

    pub(super) async fn finish_update(&mut self, checked: Result<Checked>) -> io::Result<()> {
        self.updates.worker = None;
        let result = match checked {
            Err(reason) => json!({"state":reason}),
            Ok(Checked::Current) => json!({"state":"current"}),
            Ok(Checked::Offer(release, notes)) => {
                let fields = json!({"state":"available","version":release.version,"notes":notes});
                self.updates.offered = Some(release);
                fields
            }
            Ok(Checked::Approved(release)) => {
                if self.ipc.ready
                    && self.update_idle()
                    && self.close_scan().await.is_ok()
                    && self.update_idle()
                {
                    if store::db().set("pending_update", &release.version).is_ok() {
                        self.updates.pending = Some(release);
                        return Ok(());
                    }
                    json!({"state":"failed"})
                } else {
                    json!({"state":"busy"})
                }
            }
        };
        self.event("update", result).await
    }

    pub(super) async fn report_install(&self) -> io::Result<()> {
        if let Some(version) = store::db().get::<String>("pending_update")?
            && !version.is_empty()
        {
            if version != CURRENT {
                self.event("update", json!({"state":"recovery"})).await?;
            }
            store::db().set("pending_update", "")?;
        }
        Ok(())
    }
}

// Keep the private service lock while KPM swaps the installation. The old
// process is executing from an open inode and cannot become the new agent.
pub(super) async fn install(release: &Release) -> io::Result<()> {
    if !super::DISTRIBUTION {
        return Err(io::ErrorKind::Unsupported.into());
    }
    for _ in 0..50 {
        if !Path::new("/pdata/.mercury/.launch-lock").try_exists()? {
            let result = Command::new(BRIDGE)
                .args(["--kpm-install", CURRENT, &release.version])
                .env("MERCURY_UPDATE_SHA256", &release.sha256)
                .stdin(Stdio::null())
                .status()
                .await?;
            return if result.success() {
                Ok(())
            } else {
                Err(io::Error::other("KPM installation failed"))
            };
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(io::ErrorKind::TimedOut.into())
}

pub(super) fn relaunch() -> io::Result<()> {
    Command::new(KPM)
        .args(["launch", super::PACKAGE])
        .stdin(Stdio::null())
        .spawn()?;
    Ok(())
}
