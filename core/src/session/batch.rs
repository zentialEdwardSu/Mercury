//! One decision covers only the ordered offers in this authenticated session.
use super::*;
use serde::{
    Deserialize, Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use std::collections::HashSet;

enum Input {
    File(PathBuf),
    TreeEntry(PathBuf, String, String),
    Handle(String, File),
    PreparedKindle(book::PreparedKindle),
}

pub(super) const MAX_ITEMS: usize = 10000;
pub(super) const MAX_MANIFEST: usize = 8 * 1024 * 1024;
pub(super) enum Source {
    Open(File),
    Path(PathBuf),
    Empty,
}
impl Source {
    pub fn open(self) -> Result<File> {
        match self {
            Self::Open(file) => Ok(file),
            Self::Path(path) => storage::source(&path).map(|(_, f)| f),
            Self::Empty => tempfile::tempfile().map_err(|_| "io"),
        }
    }
}
pub(super) type Prepared = VecDeque<(Source, Offer)>;

/// Local work only. A caller may start this on the Tokio runtime while dialing.
/// An authenticated session must still check the route and any retry manifest.
pub struct PreparingBatch {
    kindle: bool,
    count: usize,
    job: JoinHandle<Result<Prepared>>,
    // Closing the sender stops even readers already running on the blocking pool.
    _lifetime: watch::Sender<()>,
}

impl PreparingBatch {
    pub fn start(paths: Vec<PathBuf>, kindle: bool) -> Self {
        Self::new(paths.into_iter().map(Input::File).collect(), kindle)
    }

    /// Tree entries carry checked, slash-separated relative paths. A trailing
    /// slash denotes an empty directory, represented by a zero-byte payload.
    pub fn named(items: Vec<(PathBuf, String)>, kindle: bool) -> Self {
        let mut trees = std::collections::BTreeMap::<String, String>::new();
        Self::new(
            items
                .into_iter()
                .map(|(path, name)| {
                    if let Some((root, _)) = name.split_once('/') {
                        let tree = trees.entry(root.to_owned()).or_insert_with(wire::hex_id);
                        Input::TreeEntry(path, name, format!("tree:{tree}"))
                    } else {
                        Input::File(path)
                    }
                })
                .collect(),
            kindle,
        )
    }

    fn new(sources: Vec<Input>, kindle: bool) -> Self {
        let (lifetime, stop) = watch::channel(());
        let count = sources.len();
        let job = tokio::spawn(ordered(
            sources,
            if kindle { 1 } else { 2 },
            move |source| {
                let cancelled = || stop.has_changed().is_err();
                if cancelled() {
                    return Err("cancelled");
                }
                let (name, mut file) = match source {
                    Input::TreeEntry(path, name, kind) if !kindle => {
                        book::check_offer(&name, &kind, 0, false)?;
                        let leaf = name
                            .trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .ok_or("unsafe_name")?;
                        let mut offer = if name.ends_with('/') {
                            if !path
                                .symlink_metadata()
                                .is_ok_and(|m| m.is_dir() && !storage::is_link(&m))
                            {
                                return Err("unsafe_name");
                            }
                            Offer {
                                id: wire::hex_id(),
                                name: String::new(),
                                kind: String::new(),
                                size: 0,
                                sha256: hex::encode(Sha256::digest([])),
                            }
                        } else {
                            let (_, mut file) = storage::source(&path)?;
                            book::validate_cancellable(leaf, &mut file, false, cancelled)?
                        };
                        let source = if name.ends_with('/') {
                            Source::Empty
                        } else {
                            Source::Path(path)
                        };
                        offer.kind = kind;
                        offer.name = name;
                        return Ok((source, offer));
                    }
                    Input::TreeEntry(..) => return Err("unsupported_file_type"),
                    Input::File(path) => storage::source(&path)?,
                    Input::Handle(name, file) => (name, file),
                    Input::PreparedKindle(pdf) if kindle => {
                        return pdf.into_parts().map(|(f, o)| (Source::Open(f), o));
                    }
                    Input::PreparedKindle(_) => return Err("unsupported_file_type"),
                };
                let offer = book::validate_cancellable(&name, &mut file, kindle, cancelled)?;
                Ok((Source::Open(file), offer))
            },
        ));
        Self {
            kindle,
            count,
            job,
            _lifetime: lifetime,
        }
    }
}

impl Drop for PreparingBatch {
    fn drop(&mut self) {
        self.job.abort();
    }
}

// Refill whichever reader finishes first. Only the manifest needs FIFO order.
async fn ordered<S, T>(
    sources: Vec<S>,
    parallel: usize,
    read: impl Fn(S) -> Result<T> + Clone + Send + 'static,
) -> Result<VecDeque<T>>
where
    S: Send + 'static,
    T: Send + 'static,
{
    let mut results: Vec<_> = (0..sources.len()).map(|_| None).collect();
    let mut sources = sources.into_iter().enumerate();
    let mut readers = JoinSet::new();
    loop {
        for (index, source) in sources.by_ref().take(parallel - readers.len()) {
            let read = read.clone();
            readers.spawn_blocking(move || read(source).map(|item| (index, item)));
        }
        let Some(done) = readers.join_next().await else {
            break;
        };
        let (index, item) = done.map_err(|_| "io")??;
        results[index] = Some(item);
    }
    results.into_iter().map(|v| v.ok_or("io")).collect()
}

// Require an object even though derived struct deserializers also accept tuples.
// Flat rejects duplicate keys before a JSON map could collapse them.
struct ManifestItem(Offer);
impl<'de> Deserialize<'de> for ManifestItem {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let value = d.deserialize_map(wire::Flat)?;
        serde_json::from_value(value)
            .map(Self)
            .map_err(D::Error::custom)
    }
}
struct Manifest;
impl<'de> Visitor<'de> for Manifest {
    type Value = VecDeque<Offer>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a nonempty Mercury manifest")
    }
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut files = VecDeque::new();
        while let Some(ManifestItem(item)) = seq.next_element()? {
            if files.len() == MAX_ITEMS {
                return Err(A::Error::custom(wire::BAD));
            }
            files.push_back(item);
        }
        if files.is_empty() {
            return Err(A::Error::custom(wire::BAD));
        }
        Ok(files)
    }
}

pub(super) fn manifest(text: &str, id: &str, kindle: bool) -> Result<(VecDeque<Offer>, u64)> {
    let mut reader = serde_json::Deserializer::from_str(text);
    let files = (&mut reader)
        .deserialize_seq(Manifest)
        .map_err(|_| wire::BAD)?;
    reader.end().map_err(|_| wire::BAD)?;
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for o in &files {
        if !wire::is_hex(&o.id, 32)
            || !wire::is_hex(&o.sha256, 64)
            || o.id == id
            || !seen.insert(o.id.as_str())
        {
            return Err(wire::BAD);
        }
        book::check_offer(&o.name, &o.kind, o.size, kindle)?;
        total = total
            .checked_add(o.size)
            .filter(|n| *n <= wire::MAX)
            .ok_or("too_large")?;
    }
    Ok((files, total))
}

impl App {
    pub(super) async fn prepare(&self, batch: Command) -> Result<(Prepared, bool)> {
        let kindle = self.c.kindle_route();
        let (mut preparation, retry) = match batch {
            Command::Batch(paths) => (PreparingBatch::start(paths, kindle), None),
            Command::Resume(paths, retry) => (PreparingBatch::start(paths, kindle), Some(retry)),
            Command::Preparing(job, retry) => (job, retry),
            Command::BatchHandles(items) => (
                PreparingBatch::new(
                    items
                        .into_iter()
                        .map(|(name, file)| Input::Handle(name, file))
                        .collect(),
                    kindle,
                ),
                None,
            ),
            Command::File(path) => (PreparingBatch::start(vec![path], kindle), None),
            Command::Handle(name, file) => (
                PreparingBatch::new(vec![Input::Handle(name, file)], kindle),
                None,
            ),
            Command::PreparedKindle(pdf) => (
                PreparingBatch::new(vec![Input::PreparedKindle(pdf)], kindle),
                None,
            ),
            _ => return Err(wire::BAD),
        };
        if preparation.count == 0 || preparation.count > MAX_ITEMS {
            return Err(wire::BAD);
        }
        if preparation.kindle != kindle
            || retry.as_ref().is_some_and(|r| {
                self.recovery.is_none()
                    || r.peer != self.peer.peer_id()
                    || r.offers.len() != preparation.count
            })
        {
            return Err("mismatch");
        }
        let mut prepared = timeout(self.c.idle_budget(), &mut preparation.job)
            .await
            .map_err(|_| "expired")?
            .map_err(|_| "io")??;
        if let Some(retry) = &retry {
            for ((_, offer), prior) in prepared.iter_mut().zip(&retry.offers) {
                offer.id.clone_from(&prior.id);
                if offer.kind.starts_with("tree:") && prior.kind.starts_with("tree:") {
                    offer.kind.clone_from(&prior.kind);
                }
                if offer != prior {
                    return Err("mismatch");
                }
            }
        }
        Ok((prepared, retry.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_slow_first_reader_does_not_block_the_third_item() {
        let (release, gate) = std::sync::mpsc::channel();
        let gate = Arc::new(Mutex::new(gate));
        let order = ordered(vec![0, 1, 2], 2, move |index| {
            match index {
                0 => gate
                    .lock()
                    .unwrap()
                    .recv_timeout(3 * SECOND)
                    .map_err(|_| "stalled")?,
                2 => release.send(()).unwrap(),
                _ => {}
            }
            Ok(index)
        })
        .await
        .unwrap();
        assert_eq!(order, [0, 1, 2]);
    }

    #[test]
    fn manifest_checks_unique_ids_total_and_reader_policy() {
        let a = Offer {
            id: "aa".repeat(16),
            name: "a.pdf".into(),
            size: 2,
            kind: "pdf".into(),
            sha256: "ff".repeat(32),
        };
        let single = serde_json::to_string(&[&a]).unwrap();
        for invalid in [
            r#""size":2,"size":2"#,
            r#""extra":true,"size":2"#,
            r#""size":"2""#,
            r#""size":2.0"#,
            r#""size":false"#,
            r#""size":-1"#,
        ] {
            assert_eq!(
                manifest(&single.replace(r#""size":2"#, invalid), "", true),
                Err(wire::BAD)
            );
        }
        assert_eq!(
            manifest(
                &json!([[a.id, a.name, a.kind, a.size, a.sha256]]).to_string(),
                "",
                true
            ),
            Err(wire::BAD)
        );
        let b = Offer {
            id: "bb".repeat(16),
            name: "b.pdf".into(),
            ..a.clone()
        };
        let encode = |a: &Offer, b: &Offer| serde_json::to_string(&[a, b]).unwrap();
        assert!(manifest(&encode(&a, &a), "", true).is_err());
        let (files, total) = manifest(&encode(&a, &b), "", true).unwrap();
        assert_eq!(total, 4);
        assert_eq!(files, [a.clone(), b.clone()]);
        let bad = Offer {
            kind: "file".into(),
            name: "b.epub".into(),
            ..b
        };
        assert!(manifest(&encode(&a, &bad), "", true).is_err());
    }
}
