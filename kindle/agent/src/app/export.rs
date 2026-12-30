//! A one-shot, local handoff. Paths never travel through the UI protocol.
use super::{DOCUMENTS, HOME, annotations};
use serde::Deserialize;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Duration,
};
use tokio::{io::AsyncReadExt, runtime::Handle, sync::watch};
#[path = "../../../selection.rs"]
mod selection;
#[cfg(test)]
const TOOL: &str = "./mercury-kfx";
#[cfg(not(test))]
const TOOL: &str = if super::DISTRIBUTION {
    "/pdata/.mercury/mercury-kfx"
} else {
    "/pdata/.mercury-dev/mercury-kfx"
};
#[cfg(test)]
const SPOOL: &str = ".";
#[cfg(not(test))]
const SPOOL: &str = if super::DISTRIBUTION {
    "/mnt/us/.mercury"
} else {
    "/mnt/us/.mercury-dev"
};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    v: u8,
    #[serde(rename = "type")]
    kind: String,
    source: String,
    name: String,
    pages: u32,
}

#[derive(Clone)]
pub(super) struct Source {
    pub name: String,
    pub pages: u32,
    pub mode: &'static str,
    notes: Option<(annotations::Notes, Stamp)>,
    path: PathBuf,
    stamp: Stamp,
}
#[derive(Deserialize)]
struct Report {
    pages: u32,
    damaged: Vec<u32>,
    unlocated: u32,
}

pub(super) struct Product {
    pub pdf: mercury_core::book::PreparedKindle,
    pub dir: tempfile::TempDir,
    pub source: Source,
    pub recipient: peer_runtime::PeerId,
    pub damaged: String,
    pub unlocated: u32,
}
impl Product {
    pub fn authorized(&self, peer: peer_runtime::PeerId) -> bool {
        self.recipient == peer && self.source.unchanged()
    }
}
type Stamp = (u64, u64, u64, i64, i64);
fn stamp(p: &Path) -> io::Result<Stamp> {
    let m = fs::symlink_metadata(p)?;
    if !m.is_file() || m.len() == 0 || fs::canonicalize(p)? != p {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
}
fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn valid_relative(s: &str) -> bool {
    !s.is_empty()
        && !s.contains('\\')
        && Path::new(s)
            .components()
            .all(|p| matches!(p, Component::Normal(_)))
}
fn filename(title: &str) -> String {
    let clean = title
        .trim()
        .trim_start_matches('.')
        .chars()
        .filter(|c| !c.is_control() && !"\\/:*?\"<>|".contains(*c))
        .take(40)
        .collect::<String>();
    let name = format!("{}.pdf", clean.trim());
    if mercury_core::book::kind(&name).is_ok() {
        name
    } else {
        "Mercury.pdf".into()
    }
}
pub(super) fn take() -> Result<Option<Source>, &'static str> {
    let path = Path::new(HOME).join("share.json");
    let claimed = path.with_extension("claimed");
    match fs::rename(path, &claimed) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("share_failed"),
        _ => {}
    }
    let result = read(&claimed);
    let _ = fs::remove_file(claimed);
    result.map(Some)
}
fn read(path: &Path) -> Result<Source, &'static str> {
    let bad = "reopen_share";
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| bad)?;
    let m = file.metadata().map_err(|_| bad)?;
    if !m.is_file()
        || m.len() > 16384
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || m.modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|age| age > Duration::from_secs(90))
    {
        return Err(bad);
    }
    let h: Handoff = serde_json::from_reader(file.take(16384)).map_err(|_| bad)?;
    if h.v != 1 {
        return Err(bad);
    }
    let mut title = h.name;
    let source = match h.kind.as_str() {
        "notebook" if uuid(&h.source) => {
            #[cfg(not(test))]
            let root = Path::new("/mnt/us/.notebooks");
            // Device tests use a synthetic KDF without touching the user's notebooks.
            #[cfg(test)]
            let root = std::env::current_dir().map_err(|_| bad)?.join(".notebooks");
            root.join(h.source).join("nbk")
        }
        "book" if valid_relative(&h.source) => Path::new(DOCUMENTS).join(&h.source),
        _ => return Err(bad),
    };
    let snapshot = stamp(&source).map_err(|_| bad)?;
    let inspect = |op: &str| -> Result<serde_json::Value, &'static str> {
        let mut tool = Command::new(TOOL);
        tool.arg(op).arg(&source);
        let (_cancel, stop) = watch::channel(false);
        let info = Handle::current().block_on(run_tool(tool, stop, Duration::from_secs(30)))?;
        if !info.status.success() {
            return Err(failure(&info.stderr));
        }
        serde_json::from_slice(&info.stdout).map_err(|_| bad)
    };
    let mut notes = None;
    let (mode, pages) = if h.kind == "notebook" {
        let count = inspect("inspect")?;
        let pages = count["pages"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(bad)?;
        // 5.20.3 can omit the last blank canvas from activeContext.TotalPages.
        let extra_blank = count["trailing_blank"] == true && h.pages.checked_add(1) == Some(pages);
        if pages == 0 || (h.pages != 0 && h.pages != pages && !extra_blank) {
            return Err("page_mismatch");
        }
        ("notebook", pages)
    } else if source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
    {
        let count = inspect("inspect-pdf")?["pages"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .ok_or(bad)?;
        title = source
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(bad)?
            .into();
        ("pdf", count)
    } else {
        let (mode, pages) = match inspect("inspect-kfx")?["pdf_resources"].as_u64() {
            Some(1) => {
                let ranges = inspect("inspect-position-map")?;
                if ranges["contiguous"] != true {
                    return Err("page_order");
                }
                let count = ranges["pages"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .ok_or(bad)?;
                ("annotated", count)
            }
            Some(0) => ("book", 0),
            _ => return Err("multiple_sources"),
        };
        let linked = annotations::locate(&source, mode == "book")?;
        if let Some(stem) = source.file_stem().and_then(|s| s.to_str()) {
            title = stem.into()
        }
        if let Some(linked) = linked {
            if !linked.title.is_empty() {
                title = linked.title.clone();
            }
            let note_version = stamp(&linked.path).map_err(|_| bad)?;
            notes = Some((linked, note_version));
            (mode, pages)
        } else {
            ("pdf", pages)
        }
    };
    Ok(Source {
        name: filename(&title),
        pages,
        path: source,
        mode,
        notes,
        stamp: snapshot,
    })
}
// Both pipes must be drained while the tool runs. A full pipe otherwise
// prevents the very exit that the export worker is waiting to observe.
async fn run_tool(
    tool: Command,
    mut stop: watch::Receiver<bool>,
    budget: Duration,
) -> Result<Output, &'static str> {
    if *stop.borrow() {
        return Err("export_cancelled");
    }
    async fn bounded_read(pipe: impl tokio::io::AsyncRead + Unpin) -> io::Result<Vec<u8>> {
        const MAX: u64 = 1024 * 1024;
        let mut output = Vec::new();
        pipe.take(MAX + 1).read_to_end(&mut output).await?;
        if output.len() as u64 > MAX {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        Ok(output)
    }
    let mut child = tokio::process::Command::from(tool)
        .env_remove("MERCURY_JXR_DECODER")
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "export_tool")?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let result = tokio::select! {
        biased;
        _ = stop.wait_for(|cancelled| *cancelled) => Err("export_cancelled"),
        _ = tokio::time::sleep(budget) => Err("export_timeout"),
        result = async {
            tokio::try_join!(child.wait(), bounded_read(stdout), bounded_read(stderr))
        } => result.map_err(|_| "conversion"),
    };
    match result {
        Ok((status, report, errors)) => Ok(Output {
            status,
            stdout: report,
            stderr: errors,
        }),
        Err(reason) => {
            let _ = child.kill().await;
            Err(reason)
        }
    }
}

fn failure(stderr: &[u8]) -> &'static str {
    let s = String::from_utf8_lossy(stderr);
    if s.contains("PENDING") {
        "saving_note"
    } else if s.contains("No space") {
        "kindle_space"
    } else if s.contains("PROTECTED") || s.contains("DRM") || s.contains("ENCRYPTED") {
        "protected"
    } else {
        "incomplete_export"
    }
}
impl Source {
    fn tool(
        &self,
        op: &str,
        out: &Path,
    ) -> Result<(Command, Option<tempfile::NamedTempFile>), &'static str> {
        let mut tool = Command::new(TOOL);
        tool.arg(op).arg(&self.path);
        let mut index = None;
        if let Some((notes, _)) = &self.notes {
            use std::io::Write;
            // Keep the annotation index on private storage, outside the book volume.
            let mut tmp = tempfile::NamedTempFile::new_in(HOME).map_err(|_| "index_failed")?;
            tmp.write_all(notes.map.as_bytes())
                .map_err(|_| "index_failed")?;
            tool.arg(&notes.path).arg(tmp.path());
            index = Some(tmp);
        }
        tool.arg(out);
        Ok((tool, index))
    }

    pub async fn preview(self, first: u32) -> Result<tempfile::TempDir, &'static str> {
        let bad = "preview_failed";
        if !(1..=self.pages).contains(&first) || !self.unchanged() {
            return Err(bad);
        }
        let dir = tempfile::Builder::new()
            .prefix("preview-")
            .rand_bytes(12)
            .tempdir_in(HOME)
            .map_err(|_| bad)?;
        let (mut tool, _index) = self.tool(self.mode, &dir.path().join("preview.pdf"))?;
        tool.arg("--preview")
            .arg(self.pages.to_string())
            .arg(first.to_string());
        let (_cancel, stop) = watch::channel(false);
        let info = run_tool(tool, stop, Duration::from_secs(60)).await?;
        if !info.status.success() || !self.unchanged() {
            return Err(bad);
        }
        let report: Report = serde_json::from_slice(&info.stdout).map_err(|_| bad)?;
        if report.pages != (self.pages - first + 1).min(selection::TILES as u32) {
            return Err(bad);
        }
        Ok(dir)
    }

    fn unchanged(&self) -> bool {
        stamp(&self.path).is_ok_and(|s| s == self.stamp)
            && self
                .notes
                .as_ref()
                .is_none_or(|(notes, v)| stamp(&notes.path).is_ok_and(|s| s == *v))
    }
    pub fn current(&self) -> bool {
        self.unchanged()
            && self.notes.as_ref().is_none_or(|(notes, _)| {
                notes
                    .snapshot(self.mode == "book")
                    .is_ok_and(|map| map == notes.map)
            })
    }
    pub fn convert(
        mut self,
        recipient: peer_runtime::PeerId,
        stop: watch::Receiver<bool>,
        mode: Option<String>,
        pages: Option<String>,
        locale: &str,
    ) -> Result<Product, &'static str> {
        let selected = pages
            .as_deref()
            .map(|mask| selection::decode_pages(self.pages as usize, mask).ok_or("reselect_pages"))
            .transpose()?;
        let changed = "changed_note";
        if !self.current() {
            return Err(changed);
        }
        let root = Path::new(SPOOL);
        if !root.exists() {
            fs::create_dir(root).map_err(|_| "create_directory")?;
        }
        #[cfg(not(test))]
        if fs::canonicalize(root).ok().as_deref() != Some(root) {
            return Err("export_directory");
        }
        let dir = tempfile::Builder::new()
            .prefix("export-")
            .tempdir_in(root)
            .map_err(|_| "space")?;
        let out = dir.path().join("output.pdf");
        let op = match (self.mode, mode.as_deref()) {
            ("pdf", None) => "pdf",
            ("notebook", None) => "notebook",
            ("annotated", None) => "annotated",
            ("book", Some("book")) => "book",
            ("book", Some("summary")) => {
                let prefix = if locale == "zh-CN" {
                    "标注汇总"
                } else {
                    "Annotations"
                };
                self.name = filename(&format!("{prefix}-{}", self.name.trim_end_matches(".pdf")));
                "summary"
            }
            _ => return Err("reselect_export"),
        };
        let (mut tool, index) = self.tool(op, &out)?;
        if let Some(mask) = pages {
            tool.arg("--pages").arg(self.pages.to_string()).arg(mask);
        }
        let info =
            Handle::current().block_on(run_tool(tool, stop.clone(), Duration::from_secs(1800)))?;
        drop(index);
        if !info.status.success() {
            return Err(failure(&info.stderr));
        }
        if !self.current() {
            return Err(changed);
        }
        let report: Report =
            serde_json::from_slice(&info.stdout).map_err(|_| "pdf_verification")?;
        if report.pages == 0
            || (self.mode != "book"
                && report.pages != selected.as_ref().map_or(self.pages, |s| s.len() as u32))
            || report
                .damaged
                .iter()
                .any(|p| !(1..=report.pages).contains(p))
        {
            return Err("pages_changed");
        }
        self.pages = report.pages;
        let size = out.metadata().map_err(|_| "pdf_read")?.len();
        if size > mercury_core::book::KINDLE_LIMIT {
            return Err("pdf_large");
        }
        if size == 0 {
            return Err("pdf_empty");
        }
        let damaged = report
            .damaged
            .iter()
            .map(|p| {
                selected
                    .as_ref()
                    .map_or(*p, |s| s[*p as usize - 1] as u32 + 1)
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join(", ");
        if damaged.len() > 380 {
            return Err("pdf_corrupt");
        }
        // A large PDF can take longer to hash than a receiver's idle limit.
        // Prepare it locally and pass the same open file to the session.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&out)
            .map_err(|_| "pdf_read")?;
        let pdf = mercury_core::book::PreparedKindle::new(&self.name, file, || *stop.borrow())
            .map_err(|e| {
                if e == "cancelled" {
                    "export_cancelled"
                } else {
                    "pdf_verification"
                }
            })?;
        Ok(Product {
            pdf,
            dir,
            source: self,
            recipient,
            damaged,
            unlocated: report.unlocated,
        })
    }
}
#[cfg(test)]
pub(super) fn fixture(path: &Path) -> Source {
    let path = fs::canonicalize(path).unwrap();
    Source {
        name: "test.pdf".into(),
        pages: 1,
        mode: "notebook",
        notes: None,
        stamp: stamp(&path).unwrap(),
        path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn large_report_and_diagnostics_cannot_block_export_exit() {
        let mut tool = Command::new("/bin/sh");
        tool.arg("-c").arg("i=0; while [ $i -lt 256 ]; do printf '%1024s' a; printf '%1024s' b >&2; i=$((i+1)); done");
        let (_cancel, stop) = watch::channel(false);
        let output = run_tool(tool, stop, Duration::from_secs(5)).await.unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), 256 * 1024);
        assert_eq!(output.stderr.len(), 256 * 1024);
    }

    #[tokio::test]
    async fn excessive_tool_output_stops_the_child() {
        for stream in ["1", "2"] {
            let mut tool = Command::new("/bin/sh");
            tool.arg("-c")
                .arg(format!("while :; do printf '%4096s' x >&{stream}; done"));
            let (_cancel, stop) = watch::channel(false);
            assert_eq!(
                run_tool(tool, stop, Duration::from_secs(5))
                    .await
                    .unwrap_err(),
                "conversion"
            );
        }
    }
    #[tokio::test]
    async fn export_worker_observes_both_cancellation_and_timeout() {
        for cancel in [false, true] {
            let mut tool = Command::new("/bin/sh");
            tool.arg("-c").arg("exec sleep 20");
            let (signal, stop) = watch::channel(false);
            let budget = if cancel {
                Duration::from_secs(5)
            } else {
                Duration::from_millis(50)
            };
            let (result, ()) = tokio::join!(biased; run_tool(tool, stop, budget), async {
                if cancel { signal.send_replace(true); }
            });
            assert_eq!(
                result.unwrap_err(),
                if cancel {
                    "export_cancelled"
                } else {
                    "export_timeout"
                }
            );
        }
    }

    #[test]
    fn identity() {
        assert!(uuid("ff003322-1222-0000-0123-0000ABCDEF21"));
        assert!(!uuid("ff003322-1222-0000-0123-0000ABCDEF2/"));
        assert!(!valid_relative("/mnt/us/other"));
        assert!(!valid_relative("book/../other"));
        assert_eq!(filename("..Test/Foo"), "TestFoo.pdf");
    }
}

#[cfg(test)]
mod reader_tests {
    use super::*;
    /// Supply share.json, .notebooks/<uuid>/nbk and the converter in a
    /// private scratch directory. All generated products are owned by TempDir.
    #[test]
    #[ignore]
    fn device_handoff() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        assert!(
            std::env::current_dir()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mercury-test.")
        );
        let src = take().expect("inspect").expect("missing test request");
        assert!(take().unwrap().is_none());
        if src.pages > 1 {
            let dir = runtime.block_on(src.clone().preview(1)).expect("preview");
            let first = dir.path().join("0.png");
            assert!(fs::read(&first).unwrap().starts_with(b"\x89PNG"));
            drop(dir);
            assert!(!first.exists());
            let (_cancel, stop) = watch::channel(false);
            let mut mask = "0".repeat((src.pages as usize).div_ceil(4));
            mask.replace_range(..1, "2");
            let excerpt = src
                .clone()
                .convert([1; 32], stop, None, Some(mask), "en")
                .expect("second page");
            assert_eq!(excerpt.source.pages, 1);
            assert!(excerpt.authorized([1; 32]));
            assert!(excerpt.damaged.is_empty() || excerpt.damaged == "2");
        }
        let modes = if src.mode == "book" {
            vec![Some("book".into()), Some("summary".into())]
        } else {
            vec![None]
        };
        for mode in modes {
            let (_cancel, stop) = watch::channel(false);
            let p = src
                .clone()
                .convert([1; 32], stop, mode, None, "en")
                .expect("real conversion");
            assert!(!p.authorized([2; 32]));
            assert!(p.authorized([1; 32]));
            let tmp = p.dir.path().join("output.pdf");
            let mut pdf = fs::File::open(&tmp).unwrap();
            let offer =
                mercury_core::book::validate(&p.source.name, &mut pdf).expect("reader PDF policy");
            println!(
                "{} pages={} bytes={} unlocated={} damaged={} sha256={}",
                src.mode,
                p.source.pages,
                offer.size,
                p.unlocated,
                !p.damaged.is_empty(),
                offer.sha256
            );
            assert_eq!(p.pdf.size(), offer.size);
            drop(p);
            assert!(!tmp.exists());
        }
    }
}
