//! Only the local inbox is a destination. No remote path is ever joined before validation.
use super::{Config, Offer, book, wire::Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tempfile::NamedTempFile;

/// A verified receive published outside the filesystem inbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publication {
    pub name: String,
    pub size: u64,
    pub uri: String,
}

/// A platform destination that can prepare a private copy and expose it atomically.
/// Only the final publication is serialized with cancellation.
pub trait ReceiveDestination: Send + Sync {
    fn check_space(&self, size: u64) -> Result<()>;
    fn prepare(
        &self,
        source: &Path,
        offer: &Offer,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Box<dyn PendingPublication>>;
}

/// The prepared copy must be cleaned up on drop unless commit succeeded.
pub trait PendingPublication: Send {
    /// Expose the prepared copy. This must not perform long-running file I/O.
    fn commit(&mut self) -> Result<Publication>;
}

#[derive(Debug)]
pub(crate) enum SavedDestination {
    File(PathBuf),
    Published(Publication),
}

#[derive(Clone, Default)]
pub(crate) struct Commit(Arc<Mutex<Phase>>);
#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Pending,
    Cancelled,
    Publishing,
}
impl Commit {
    pub fn try_cancel(&self) -> bool {
        let mut phase = self.0.lock().unwrap();
        if matches!(*phase, Phase::Publishing) {
            return false;
        }
        *phase = Phase::Cancelled;
        true
    }

    // Claim the publication before invoking a filesystem or platform call.
    // The session actor must be able to arbitrate cancellation during that call.
    fn begin_publication(&self) -> Result<()> {
        let mut phase = self.0.lock().unwrap();
        if matches!(*phase, Phase::Cancelled) {
            return Err("cancelled");
        }
        *phase = Phase::Publishing;
        Ok(())
    }
    pub fn check(&self) -> Result<()> {
        if matches!(*self.0.lock().unwrap(), Phase::Cancelled) {
            Err("cancelled")
        } else {
            Ok(())
        }
    }
}

pub(crate) fn is_link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    m.is_symlink()
}

fn plain(path: &Path) -> Result<()> {
    for p in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match p.symlink_metadata() {
            Ok(m) if is_link(&m) => return Err("unsafe_name"),
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err("io"),
        }
    }
    Ok(())
}

pub fn source(path: &Path) -> Result<(String, File)> {
    plain(path)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("unsafe_name")?;
    book::safe_name(name, false)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(1);
    }
    let file = options.open(path).map_err(|_| "io")?;
    let metadata = file.metadata().map_err(|_| "io")?;
    if is_link(&metadata) || !metadata.is_file() {
        return Err("unsafe_name");
    }
    Ok((name.to_owned(), file))
}

#[cfg(unix)]
fn available(path: &Path) -> Result<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| "io")?;
    let mut stats = std::mem::MaybeUninit::uninit();
    // SAFETY: the path is NUL terminated and the result is read only after a successful call.
    let s = unsafe {
        if libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
            return Err("io");
        }
        stats.assume_init()
    };
    Ok((s.f_bavail as u128 * s.f_frsize as u128).min(u64::MAX as u128) as u64)
}
#[cfg(windows)]
pub fn available(path: &Path) -> Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut size = 0;
    // SAFETY: wide is NUL terminated and the two unused output pointers are optional.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut size,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 { Ok(size) } else { Err("io") }
}

pub(crate) fn stage(
    c: &Config,
    offer: &Offer,
    destination: Option<&dyn ReceiveDestination>,
) -> Result<NamedTempFile> {
    check_space(c, offer.size, destination)?;
    tempfile::Builder::new()
        .prefix(".peer-")
        .rand_bytes(16)
        .suffix(".part")
        .tempfile_in(&c.inbox)
        .map_err(|_| "io")
}

pub(crate) fn check_space(
    c: &Config,
    size: u64,
    destination: Option<&dyn ReceiveDestination>,
) -> Result<()> {
    check_remaining(c, size, 0, destination)
}

pub(crate) fn check_remaining(
    c: &Config,
    size: u64,
    retained: u64,
    destination: Option<&dyn ReceiveDestination>,
) -> Result<()> {
    plain(&c.inbox)?;
    fs::create_dir_all(&c.inbox).map_err(|_| "io")?;
    plain(&c.inbox)?;
    #[cfg(unix)]
    if c.kindle {
        use std::os::unix::fs::MetadataExt;
        let parent = c.inbox.parent().ok_or("io")?;
        if parent.metadata().map_err(|_| "io")?.dev() != c.inbox.metadata().map_err(|_| "io")?.dev()
        {
            return Err("unsafe_name");
        }
    }
    let space = size
        .checked_mul(if c.kindle || destination.is_some() {
            2
        } else {
            1
        })
        .and_then(|n| n.checked_sub(retained))
        .and_then(|n| n.checked_add(8 * 1024 * 1024))
        .ok_or("no_space")?;
    if available(&c.inbox)? < space {
        return Err("no_space");
    }
    if let Some(destination) = destination {
        destination.check_space(size)?;
    }
    Ok(())
}

type TreeIndex = std::collections::BTreeMap<(peer_runtime::PeerId, PathBuf, String), Tree>;

/// A remote tree nonce is only a lookup key. Never use it as a directory
/// path or as authority for a different peer or destination.
#[derive(Default, Clone)]
pub(crate) struct Trees(Arc<Mutex<TreeIndex>>, Arc<()>);
struct Tree {
    original: String,
    local_id: String,
    root: PathBuf,
    touched: std::time::Instant,
    owner: std::sync::Weak<()>,
}

fn collision_name(stem: &str, ext: &str, number: u32, kindle: bool) -> Result<String> {
    let suffix = format!(" ({number}){ext}");
    let budget = book::NAME_LIMIT.saturating_sub(suffix.len());
    let mut prefix = &stem[..stem.floor_char_boundary(budget)];
    // Compatibility normalization may expand some characters.
    while !prefix.is_empty() {
        let name = format!("{prefix}{suffix}");
        if book::safe_name(&name, kindle).is_ok() {
            return Ok(name);
        }
        prefix = &prefix[..prefix.floor_char_boundary(prefix.len() - 1)];
    }
    Err("unsafe_name")
}

fn plain_dir(dir: &Path) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !is_link(&m))
}

impl Trees {
    /// Pin the root across arbitrarily slow file transfers. A different
    /// connection must never evict an active tree while sweeping old entries.
    pub fn session(&self) -> Self {
        Self(self.0.clone(), Arc::new(()))
    }
    pub fn forget(&self, peer: peer_runtime::PeerId) {
        self.0.lock().unwrap().retain(|(p, _, _), _| *p != peer);
    }
    fn resolve(
        &self,
        peer: peer_runtime::PeerId,
        base: &Path,
        offer: &Offer,
        external: bool,
    ) -> Result<(PathBuf, String)> {
        let mut trees = self.0.lock().unwrap();
        let (root, tail) = offer.name.split_once('/').ok_or("unsafe_name")?;
        let key = (peer, base.to_owned(), offer.kind.clone());
        trees.retain(|k, v| {
            k == &key
                || v.owner.strong_count() != 0
                || v.touched.elapsed() < std::time::Duration::from_secs(300)
        });
        if !trees.contains_key(&key) {
            if trees.len() >= 1024 || trees.keys().filter(|(p, _, _)| *p == peer).count() >= 128 {
                return Err("busy");
            }
            let mut target = base.join(root);
            if !external {
                plain(base)?;
                for number in 0..10000 {
                    if number > 0 {
                        let candidate = collision_name(root, "", number, false)?;
                        target = base.join(candidate);
                    }
                    match fs::create_dir(&target) {
                        Ok(()) => break,
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && number < 9999 => {
                            continue;
                        }
                        Err(_) => return Err("io"),
                    }
                }
            }
            trees.insert(
                key.clone(),
                Tree {
                    original: root.to_owned(),
                    root: target,
                    local_id: crate::wire::hex_id(),
                    touched: std::time::Instant::now(),
                    owner: Arc::downgrade(&self.1),
                },
            );
        }
        let tree = trees.get_mut(&key).unwrap();
        if tree.original != root {
            return Err("mismatch");
        }
        tree.touched = std::time::Instant::now();
        tree.owner = Arc::downgrade(&self.1);
        let mut dir = tree.root.clone();
        if !external {
            plain(&dir)?;
            if !plain_dir(&dir) {
                return Err("io");
            }
            for component in tail.split('/').take(tail.matches('/').count()) {
                dir.push(component);
                plain(&dir)?;
                match fs::create_dir(&dir) {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists && plain_dir(&dir) => (),
                    Err(_) => return Err("io"),
                }
                plain(&dir)?;
            }
        }
        Ok((dir, tree.local_id.clone()))
    }
}

pub(crate) fn publish(
    mut tmp: NamedTempFile,
    c: &Config,
    offer: &Offer,
    commit: &Commit,
    destination: Option<&dyn ReceiveDestination>,
    trees: &Trees,
    peer: peer_runtime::PeerId,
) -> Result<SavedDestination> {
    commit.check()?;
    let is_tree = offer.kind.starts_with("tree:");
    book::check_offer(&offer.name, &offer.kind, offer.size, c.kindle_route())?;
    let leaf = offer
        .name
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .ok_or("unsafe_name")?;
    let verified = book::validate_cancellable(leaf, tmp.as_file_mut(), c.kindle_route(), || {
        commit.check().is_err()
    })?;
    if verified.size != offer.size {
        return Err("length");
    }
    if verified.sha256 != offer.sha256 {
        return Err("hash");
    }
    tmp.as_file().sync_all().map_err(|_| "io")?;
    let name = book::canonical(leaf, c.kindle_route())?;
    if is_tree && destination.is_none() {
        commit.begin_publication()?;
    }
    let (inbox, local) = if is_tree {
        trees.resolve(peer, &c.inbox, offer, destination.is_some())?
    } else {
        (c.inbox.clone(), String::new())
    };
    if let Some(destination) = destination {
        commit.check()?;
        let offer = if is_tree {
            Offer {
                kind: format!("tree:{local}"),
                ..offer.clone()
            }
        } else {
            Offer {
                name,
                ..offer.clone()
            }
        };
        let mut pending = destination.prepare(tmp.path(), &offer, &|| commit.check().is_err())?;
        commit.begin_publication()?;
        return pending.commit().map(SavedDestination::Published);
    }
    let (stem, ext) = name.split_at(name.rfind('.').unwrap_or(name.len()));
    plain(&inbox)?;
    if is_tree && offer.name.ends_with('/') {
        return Ok(SavedDestination::File(inbox));
    }
    if !c.kindle && !is_tree {
        commit.begin_publication()?;
    }
    for i in 0..10000 {
        commit.check()?;
        let candidate = if i == 0 {
            name.clone()
        } else {
            collision_name(stem, ext, i, c.kindle_route())?
        };
        let dest = inbox.join(candidate);
        if c.kindle {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o644).custom_flags(libc::O_NOFOLLOW);
            }
            let mut out = match options.open(&dest) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                _ => return Err("io"),
            };
            let copied = (|| {
                let mut buf = vec![0; book::CHUNK];
                let mut hash = Sha256::new();
                let mut size = 0;
                loop {
                    commit.check()?;
                    let n = tmp.read(&mut buf).map_err(|_| "io")?;
                    if n == 0 {
                        break;
                    }
                    size += n as u64;
                    if size > offer.size {
                        return Err("length");
                    }
                    out.write_all(&buf[..n]).map_err(|_| "io")?;
                    hash.update(&buf[..n]);
                }
                if size != offer.size || hex::encode(hash.finalize()) != offer.sha256 {
                    return Err("hash");
                }
                out.sync_all().map_err(|_| "io")?;
                #[cfg(unix)]
                {
                    use std::os::fd::IntoRawFd;
                    // SAFETY: consume the owned descriptor exactly once, including on close failure.
                    if unsafe { libc::close(out.into_raw_fd()) } != 0 {
                        return Err("io");
                    }
                }
                #[cfg(windows)]
                drop(out);
                commit.begin_publication()
            })();
            if let Err(e) = copied {
                let _ = fs::remove_file(&dest);
                return Err(e);
            }
            // Dropping the owned temporary file unlinks only its private .part.
            drop(tmp);
            return Ok(SavedDestination::File(dest));
        }
        match tmp.persist_noclobber(&dest) {
            Ok(_) => return Ok(SavedDestination::File(dest)),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => tmp = e.file,
            Err(_) => return Err("io"),
        }
    }
    Err("conflict")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn collisions_preserve_utf8_and_extensions_at_the_name_limit() {
        let stem = "界".repeat(58) + "ab";
        assert_eq!(stem.len() + 4, 180);
        let candidate = collision_name(&stem, ".pdf", 1, true).unwrap();
        assert_eq!(candidate, "界".repeat(57) + " (1).pdf");
        let root = "界".repeat(60);
        assert_eq!(
            collision_name(&root, "", 1, false).unwrap(),
            "界".repeat(58) + " (1)"
        );
    }

    #[derive(Default)]
    struct Calls {
        space: AtomicUsize,
        prepare: AtomicUsize,
        commit: AtomicUsize,
        discard: AtomicUsize,
    }

    struct Destination {
        calls: Arc<Calls>,
        cancel_during_prepare: Option<Commit>,
        fail_commit: bool,
    }

    struct Pending {
        calls: Arc<Calls>,
        fail: bool,
        saved: bool,
        size: u64,
    }

    impl ReceiveDestination for Destination {
        fn check_space(&self, size: u64) -> Result<()> {
            assert_eq!(size, 4);
            self.calls.space.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn prepare(
            &self,
            source: &Path,
            offer: &Offer,
            cancelled: &dyn Fn() -> bool,
        ) -> Result<Box<dyn PendingPublication>> {
            assert_eq!(fs::read(source).unwrap(), b"data");
            assert_eq!(offer.name, "caf\u{e9}.txt");
            assert!(!cancelled());
            self.calls.prepare.fetch_add(1, Ordering::SeqCst);
            if let Some(commit) = &self.cancel_during_prepare {
                assert!(commit.try_cancel());
                assert!(cancelled());
            }
            Ok(Box::new(Pending {
                calls: self.calls.clone(),
                fail: self.fail_commit,
                saved: false,
                size: offer.size,
            }))
        }
    }

    impl PendingPublication for Pending {
        fn commit(&mut self) -> Result<Publication> {
            self.calls.commit.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err("io");
            }
            self.saved = true;
            Ok(Publication {
                name: "caf\u{e9} (1).txt".into(),
                size: self.size,
                uri: "content://media/external_primary/downloads/1".into(),
            })
        }
    }

    impl Drop for Pending {
        fn drop(&mut self) {
            if !self.saved {
                self.calls.discard.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    #[test]
    fn one_peer_cannot_reserve_the_whole_tree_index() {
        let trees = Trees::default();
        let mut offer = Offer {
            name: "folder/x".into(),
            kind: String::new(),
            id: "ab".repeat(16),
            size: 0,
            sha256: "00".repeat(32),
        };
        for i in 0..128 {
            offer.kind = format!("tree:{i:032x}");
            trees
                .resolve([1; 32], Path::new("inbox"), &offer, true)
                .unwrap();
        }
        offer.kind = format!("tree:{}", "fe".repeat(16));
        assert_eq!(
            trees.resolve([1; 32], Path::new("inbox"), &offer, true),
            Err("busy")
        );
        assert!(
            trees
                .resolve([2; 32], Path::new("inbox"), &offer, true)
                .is_ok()
        );
    }

    #[test]
    fn a_slow_tree_keeps_its_directory_during_parallel_transfers() {
        let root = tempfile::tempdir().unwrap();
        let trees = Trees::default();
        let session = trees.session();
        let mut offer = Offer {
            name: "folder/a.txt".into(),
            kind: format!("tree:{}", "ab".repeat(16)),
            id: "00".repeat(16),
            size: 0,
            sha256: "00".repeat(32),
        };
        let first = session
            .resolve([1; 32], root.path(), &offer, false)
            .unwrap();
        trees.0.lock().unwrap().values_mut().next().unwrap().touched -=
            std::time::Duration::from_secs(301);
        let other = trees
            .session()
            .resolve([2; 32], root.path(), &offer, false)
            .unwrap();
        assert_ne!(first.0, other.0);
        offer.name = "folder/b.txt".into();
        assert_eq!(
            first,
            session
                .resolve([1; 32], root.path(), &offer, false)
                .unwrap()
        );
    }
    #[test]
    fn platform_publication_is_verified_committed_and_cleaned_up() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config {
            platform: "android".into(),
            network: "auto".into(),
            central: false,
            nonce: [0; 4],
            remote: Some("windows".into()),
            inbox: temp.path().join("inbox"),
            kindle: false,
            disrupted: false,
        };

        for (bad_hash, cancelled, fail_commit) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
            (false, false, false),
        ] {
            let calls = Arc::new(Calls::default());
            let commit = Commit::default();
            let destination = Destination {
                calls: calls.clone(),
                cancel_during_prepare: cancelled.then(|| commit.clone()),
                fail_commit,
            };
            let offer = Offer {
                id: "ab".repeat(16),
                name: "cafe\u{301}.txt".into(),
                size: 4,
                kind: "file".into(),
                sha256: if bad_hash {
                    "00".repeat(32)
                } else {
                    hex::encode(Sha256::digest(b"data"))
                },
            };
            let mut tmp = stage(&config, &offer, Some(&destination)).unwrap();
            tmp.write_all(b"data").unwrap();
            let result = publish(
                tmp,
                &config,
                &offer,
                &commit,
                Some(&destination),
                &Trees::default(),
                [0; 32],
            );
            match (bad_hash, cancelled, fail_commit) {
                (true, _, _) => assert_eq!(result.unwrap_err(), "hash"),
                (_, true, _) => assert_eq!(result.unwrap_err(), "cancelled"),
                (_, _, true) => assert_eq!(result.unwrap_err(), "io"),
                _ => {
                    let SavedDestination::Published(receipt) = result.unwrap() else {
                        panic!("expected published receipt");
                    };
                    assert_eq!(receipt.name, "caf\u{e9} (1).txt");
                    assert_eq!(receipt.size, offer.size);
                    assert_eq!(receipt.uri, "content://media/external_primary/downloads/1");
                }
            }
            assert_eq!(calls.space.load(Ordering::SeqCst), 1);
            assert_eq!(calls.prepare.load(Ordering::SeqCst), usize::from(!bad_hash));
            assert_eq!(
                calls.commit.load(Ordering::SeqCst),
                usize::from(!bad_hash && !cancelled)
            );
            assert_eq!(
                calls.discard.load(Ordering::SeqCst),
                usize::from(!bad_hash && (cancelled || fail_commit))
            );
            assert_eq!(commit.try_cancel(), bad_hash || cancelled);
            assert_eq!(fs::read_dir(&config.inbox).unwrap().count(), 0);
        }
    }
}
