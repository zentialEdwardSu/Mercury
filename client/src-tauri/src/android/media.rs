//! Publish verified Rust staging files into Android Downloads.
use mercury_core::database::SqliteStore;
use mercury_core::{Offer, PendingPublication, Publication, ReceiveDestination, book};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};
use tauri::{AppHandle, Manager, Url};
use tauri_plugin_fs::{FsExt, OpenOptions};

pub struct MediaStore {
    db: SqliteStore,
    app: AppHandle,
}

impl MediaStore {
    pub fn new(app: &AppHandle, db: SqliteStore) -> Self {
        Self {
            db,
            app: app.clone(),
        }
    }
}

fn media_error(error: String) -> &'static str {
    if error.contains("no_space") || error.contains("ENOSPC") || error.contains("No space left") {
        "no_space"
    } else {
        "io"
    }
}

fn io_error(error: io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::StorageFull {
        "no_space"
    } else {
        media_error(error.to_string())
    }
}

fn mime(kind: &str) -> &'static str {
    match kind {
        "pdf" => "application/pdf",
        "mobi" => "application/x-mobipocket-ebook",
        "azw3" => "application/vnd.amazon.ebook",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn open_content(app: &AppHandle, uri: &str, write: bool) -> io::Result<File> {
    let url = Url::parse(uri).map_err(io::Error::other)?;
    if url.scheme() != "content" {
        return Err(io::Error::other("invalid MediaStore URI"));
    }
    let mut options = OpenOptions::new();
    if write {
        options.write(true).truncate(true);
    } else {
        options.read(true);
    }
    app.fs().open(url, options)
}

fn copy_checked(
    mut input: File,
    mut output: Option<&mut File>,
    size: u64,
    cancelled: &dyn Fn() -> bool,
) -> Result<String, &'static str> {
    let mut buffer = vec![0; 65536];
    let mut digest = Sha256::new();
    let mut copied = 0;
    loop {
        if cancelled() {
            return Err("cancelled");
        }
        let length = input.read(&mut buffer).map_err(io_error)?;
        if length == 0 {
            break;
        }
        copied += length as u64;
        if copied > size {
            return Err("length");
        }
        if let Some(output) = output.as_mut() {
            output.write_all(&buffer[..length]).map_err(io_error)?;
        }
        digest.update(&buffer[..length]);
    }
    if copied != size {
        return Err("length");
    }
    Ok(hex::encode(digest.finalize()))
}

fn release_row(db: &SqliteStore, uri: &str) -> io::Result<()> {
    db.write(|tx| {
        tx.execute("DELETE FROM pending_downloads WHERE uri=?", [uri])
            .map(drop)
    })
}

struct PendingRow {
    db: SqliteStore,
    app: AppHandle,
    publication: Publication,
    committed: bool,
    tree: bool,
    directory: bool,
}

impl Drop for PendingRow {
    fn drop(&mut self) {
        if !self.committed
            && super::call(
                &self.app,
                if self.tree {"folderDiscard"}else{"mediaDiscard"},
                json!({"uri":self.publication.uri,"name":self.publication.name,"size":self.publication.size,"directory":self.directory}),
            )
            .is_ok()
        {
            let _ = release_row(&self.db, &self.publication.uri);
        }
    }
}

impl PendingPublication for PendingRow {
    fn commit(&mut self) -> Result<Publication, &'static str> {
        let result=super::call(
            &self.app,
            if self.tree {"folderCommit"}else{"mediaCommit"},
            json!({"uri":self.publication.uri,"name":self.publication.name,"size":self.publication.size,"directory":self.directory}),
        ).map_err(media_error)?;
        self.committed = true;
        if self.tree {
            self.publication.uri = result["uri"].as_str().ok_or("io")?.to_owned();
            self.publication.name = result["name"].as_str().ok_or("io")?.to_owned();
            return Ok(self.publication.clone());
        }
        // The system has published the file. A failed cleanup can be retried
        // on startup and must not change an acknowledged publication.
        let _ = release_row(&self.db, &self.publication.uri);
        Ok(self.publication.clone())
    }
}

impl ReceiveDestination for MediaStore {
    fn check_space(&self, size: u64) -> Result<(), &'static str> {
        super::call(&self.app, "mediaCheckSpace", json!({"size":size})).map_err(media_error)?;
        Ok(())
    }

    fn prepare(
        &self,
        source: &Path,
        offer: &Offer,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Box<dyn PendingPublication>, &'static str> {
        if cancelled() {
            return Err("cancelled");
        }
        let tree = offer.kind.strip_prefix("tree:");
        let directory = offer.name.ends_with('/');
        let row = if let Some(key) = tree {
            super::call(&self.app, "folderDestination", json!({})).map_err(media_error)?;
            if cancelled() {
                return Err("cancelled");
            }
            super::call(
                &self.app,
                "folderPrepare",
                json!({"tree":key,"relative":offer.name,"size":offer.size,"directory":directory}),
            )
            .map_err(media_error)?
        } else {
            super::call(
                &self.app,
                "mediaReserve",
                json!({"name":offer.name,"mimeType":mime(&offer.kind)}),
            )
            .map_err(media_error)?
        };
        let uri = row["uri"].as_str().ok_or("io")?.to_owned();
        let pending = PendingRow {
            db: self.db.clone(),
            app: self.app.clone(),
            publication: Publication {
                name: row["name"].as_str().unwrap_or_default().to_owned(),
                size: offer.size,
                uri,
            },
            committed: false,
            tree: tree.is_some(),
            directory,
        };
        if tree.is_none() {
            self.db
                .write(|tx| {
                    tx.execute(
                        "INSERT INTO pending_downloads VALUES(?)",
                        [&pending.publication.uri],
                    )
                    .map(drop)
                })
                .map_err(io_error)?;
        }
        let name = &pending.publication.name;
        let kindle = tree.is_none() && offer.kind != "file";
        book::canonical(name, kindle)?;
        if kindle && book::kind(name)? != offer.kind {
            return Err("unsupported_file_type");
        }
        if cancelled() {
            return Err("cancelled");
        }
        if directory {
            return Ok(Box::new(pending));
        }
        let uri = &pending.publication.uri;
        let mut output = open_content(&self.app, uri, true).map_err(io_error)?;
        let input = File::open(source).map_err(io_error)?;
        if copy_checked(input, Some(&mut output), offer.size, cancelled)? != offer.sha256 {
            return Err("hash");
        }
        output.sync_all().map_err(io_error)?;
        // Check close as well as sync, then reopen the pending row to verify its bytes.
        use std::os::fd::IntoRawFd;
        // SAFETY: ownership of the file descriptor is consumed exactly once.
        if unsafe { libc::close(output.into_raw_fd()) } != 0 {
            return Err(io_error(io::Error::last_os_error()));
        }
        let input = open_content(&self.app, uri, false).map_err(io_error)?;
        if copy_checked(input, None, offer.size, cancelled)? != offer.sha256 {
            return Err("hash");
        }
        Ok(Box::new(pending))
    }
}

pub fn recover(app: &AppHandle, staging: &Path, db: &SqliteStore) -> Result<(), String> {
    let rows: Vec<String> = db
        .read(|db| {
            db.prepare("SELECT uri FROM pending_downloads")?
                .query_map([], |r| r.get(0))?
                .collect()
        })
        .map_err(super::err)?;
    for uri in rows {
        if super::call(app, "mediaDiscard", json!({"uri":uri})).is_ok() {
            release_row(db, &uri).map_err(super::err)?;
        }
    }
    super::call(app, "mediaRecover", json!({}))?;
    fs::create_dir_all(staging).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(staging).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let temporary = name
            .to_str()
            .and_then(|name| name.strip_prefix(".peer-"))
            .and_then(|name| name.strip_suffix(".part"))
            .is_some_and(|name| {
                name.len() == 16 && name.bytes().all(|b| b.is_ascii_alphanumeric())
            });
        if temporary && entry.file_type().map_err(|e| e.to_string())?.is_file() {
            fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn delete_received(app: &AppHandle, uri: &str, name: &str, size: u64) -> Result<(), String> {
    super::call(
        app,
        "mediaDelete",
        json!({"uri":uri,"name":name,"size":size}),
    )?;
    Ok(())
}

pub struct ShareFile {
    pub url: String,
    pub name: String,
    pub mime_type: String,
    // ShareHub copies the local file when the chooser opens. Keep it alive until then.
    _directory: tempfile::TempDir,
}

pub fn prepare_share(
    app: &AppHandle,
    uri: &str,
    name: &str,
    size: u64,
) -> Result<ShareFile, String> {
    let row: Value = super::call(
        app,
        "mediaInspect",
        json!({"uri":uri,"name":name,"size":size}),
    )?;
    let safe = book::canonical(name, false).map_err(|_| "invalid_inbox_name")?;
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let directory = tempfile::Builder::new()
        .prefix("mercury-share-")
        .tempdir_in(cache)
        .map_err(|e| e.to_string())?;
    let path = directory.path().join(&safe);
    let input = open_content(app, uri, false).map_err(|e| e.to_string())?;
    let mut output = File::create_new(&path).map_err(|e| e.to_string())?;
    copy_checked(input, Some(&mut output), size, &|| false).map_err(|_| "unreadable_received")?;
    drop(output);
    let url = Url::from_file_path(path).map_err(|_| "read_received_failed")?;
    Ok(ShareFile {
        url: url.to_string(),
        name: safe,
        mime_type: row["mimeType"]
            .as_str()
            .unwrap_or("application/octet-stream")
            .into(),
        _directory: directory,
    })
}
