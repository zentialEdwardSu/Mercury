//! Private Android payloads stay in files. SQLite owns the draft, including
//! send receipts that still need their local payload cleaned up.
use super::{Item, Model, Result, err};
use super::{SqliteStore, persistence};
use serde::Deserialize;
use serde_json::Value;
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn records(root: &Path) -> Result<Vec<Item>> {
    let outbox = root.join("mercury-outbox");
    fs::create_dir_all(&outbox).map_err(err)?;
    let mut files = Vec::new();
    for dir in fs::read_dir(outbox).map_err(err)? {
        let dir = dir.map_err(err)?;
        let id = dir.file_name().to_string_lossy().into_owned();
        if !valid_id(&id) || !dir.file_type().map_err(err)?.is_dir() {
            continue;
        }
        let mut entries = fs::read_dir(dir.path()).map_err(err)?;
        let Some(entry) = entries.next().transpose().map_err(err)? else {
            continue;
        };
        if entries.next().is_some() || !entry.file_type().map_err(err)?.is_file() {
            continue;
        }
        let mut item = Item::new(entry.path())?;
        item.id = id;
        files.push((dir.metadata().map_err(err)?.modified().map_err(err)?, item));
    }
    files.sort_by_key(|(time, _)| *time);
    Ok(files.into_iter().map(|(_, item)| item).collect())
}

pub fn remove(root: &Path, item: &Item) -> Result<()> {
    let dir = root.join("mercury-outbox").join(&item.id);
    if !valid_id(&item.id)
        || item.path.parent() != Some(dir.as_path())
        || !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
    {
        return Err("outbox_invalid".into());
    }
    fs::remove_file(&item.path).map_err(err)?;
    let _ = fs::remove_dir(dir);
    Ok(())
}

pub fn import(root: &Path, id: &str, name: &str, mut source: impl Read) -> Result<Item> {
    let safe = mercury_core::book::canonical(name, false).map_err(|_| "filename_invalid")?;
    if !valid_id(id) {
        return Err("file_id_invalid".into());
    }
    let outbox = root.join("mercury-outbox");
    let scratch = tempfile::Builder::new()
        .prefix("import-")
        .tempdir_in(&outbox)
        .map_err(err)?;
    let mut f = fs::File::create_new(scratch.path().join(&safe)).map_err(err)?;
    io::copy(&mut source, &mut f).map_err(err)?;
    f.sync_all().map_err(err)?;
    drop(f);
    let dir = outbox.join(id);
    fs::rename(scratch.path(), &dir).map_err(err)?;
    let mut item = Item::new(dir.join(safe))?;
    item.id = id.to_owned();
    Ok(item)
}

#[derive(Deserialize)]
struct Manifest {
    items: Vec<Value>,
}
/// ShareHub only offers a whole-blob read and a clear-all operation. Claim its
/// manifest on the Android UI thread, then move the private files without a
/// second copy. A fresh share can arrive while this manifest is being drained.
pub fn consume_shares(root: &Path) -> Result<()> {
    let inbox = root.join("sharehub");
    let manifest = inbox.join("mercury-import.json");
    if !manifest.exists() {
        return Ok(());
    }
    let batch: Manifest =
        serde_json::from_slice(&fs::read(&manifest).map_err(err)?).map_err(err)?;
    let mut retry = false;
    let mut invalid = false;
    for entry in batch.items {
        if !matches!(entry["kind"].as_str(), Some("image" | "file")) {
            continue;
        }
        let raw = entry["id"].as_str().unwrap_or_default();
        let id = raw.replace('-', "");
        let file = entry["file"].as_str().unwrap_or_default();
        if !valid_id(&id) || !file.starts_with(raw) || file.contains(['/', '\\', ':']) {
            invalid = true;
            continue;
        }
        let source = inbox.join(file);
        let Ok(name) =
            mercury_core::book::canonical(entry["name"].as_str().unwrap_or_default(), false)
        else {
            invalid = true;
            let _ = fs::remove_file(source);
            continue;
        };
        let dir = root.join("mercury-outbox").join(&id);
        let target = dir.join(name);
        let moved = || -> io::Result<()> {
            if target.is_file() && !source.exists() {
                return Ok(());
            }
            if !source.symlink_metadata()?.is_file() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            if !dir.exists() {
                fs::create_dir(&dir)?
            }
            if !dir.symlink_metadata()?.is_dir() || fs::read_dir(&dir)?.next().is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(&source, &target)
        };
        if let Err(e) = moved() {
            match e.kind() {
                // Unrecoverable entries must not prevent subsequent shares.
                io::ErrorKind::NotFound
                | io::ErrorKind::AlreadyExists
                | io::ErrorKind::InvalidInput => invalid = true,
                _ => retry = true,
            }
        }
    }
    // Keep the original ShareHub handoff until all moves are complete.
    // A repeated entry whose target already exists is idempotent.
    if retry {
        return Err("share_import_failed".into());
    }
    fs::remove_file(manifest).map_err(err)?;
    if invalid {
        return Err("share_missing".into());
    }
    Ok(())
}

fn device_name(name: &str) -> String {
    let mut text = String::new();
    for ch in name
        .trim()
        .chars()
        .filter(|&c| !mercury_core::book::invisible(c))
    {
        if text.len() + ch.len_utf8() > 48 {
            break;
        }
        text.push(ch)
    }
    if text.is_empty() {
        "Android".into()
    } else {
        text
    }
}

fn forget_copy(db: &SqliteStore, id: &str) -> Result<()> {
    db.write(|tx| {
        tx.execute("DELETE FROM outbox_cleanup WHERE item_id=?", [id])
            .map(drop)
    })
    .map_err(err)
}

pub fn finish_cleanup(db: &SqliteStore, root: &Path, item: &Item) -> Result<()> {
    if let Ok(relative) = item.path.strip_prefix(root.join("mercury-folders")) {
        let mut components = relative.components();
        let key = components
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .ok_or("outbox_invalid")?;
        if !valid_id(key)
            || components.next().is_none()
            || !relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err("outbox_invalid".into());
        }
        let base = root.join("mercury-folders");
        if item.path.canonicalize().map_err(err)? != item.path {
            return Err("outbox_invalid".into());
        }
        if item.name.ends_with('/') {
            fs::remove_dir(&item.path).map_err(err)?;
        } else {
            fs::remove_file(&item.path).map_err(err)?;
        }
        for dir in item.path.ancestors().skip(1) {
            if dir == base || fs::remove_dir(dir).is_err() {
                break;
            }
        }
    } else {
        remove(root, item)?;
    }
    forget_copy(db, &item.id)
}

pub fn pending(db: &SqliteStore, root: &Path) -> Result<Vec<Item>> {
    pending_except(db, root, &Default::default())
}
pub fn pending_except(
    db: &SqliteStore,
    root: &Path,
    protected: &std::collections::BTreeMap<String, Item>,
) -> Result<Vec<Item>> {
    let mut files = records(root)?;
    let cleanup = persistence::cleanup(db).map_err(err)?;
    for id in &cleanup {
        if protected.contains_key(id) {
            continue;
        }
        if let Some(item) = files.iter().find(|f| &f.id == id) {
            let _ = finish_cleanup(db, root, item);
        } else if valid_id(id)
            && root
                .join("mercury-outbox")
                .join(id)
                .try_exists()
                .is_ok_and(|exists| !exists)
        {
            let _ = forget_copy(db, id);
        }
    }
    files.retain(|f| !cleanup.contains(&f.id));
    let draft = persistence::draft(db, "Android".into()).map_err(err)?;
    files.extend(
        draft.files.into_iter().filter(|f| {
            f.path.starts_with(root.join("mercury-folders")) && !cleanup.contains(&f.id)
        }),
    );
    Ok(files)
}

pub fn load(root: &Path, name: &str) -> Result<Model> {
    let mut m = Model::load_named(root, device_name(name)).map_err(err)?;
    let files = pending(&m.db, root)?;
    if m.draft.files != files {
        m.draft(|d| d.files = files)?;
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn save(path: std::path::PathBuf, v: &Value) -> io::Result<()> {
        fs::write(path, v.to_string())
    }
    const ID: &str = "1234567890abcdef1234567890abcdef";
    #[test]
    fn only_completed_copies_are_listed_and_removable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(records(root).unwrap().is_empty());
        let source = root.join("original.txt");
        fs::write(&source, "original").unwrap();
        assert!(import(root, ID, "../escape", io::empty()).is_err());
        let item = import(root, ID, "文档.txt", fs::File::open(&source).unwrap()).unwrap();
        assert_eq!(records(root).unwrap()[0].id, ID);
        assert_eq!(fs::read(&item.path).unwrap(), b"original");
        assert!(remove(root, &Item::new(source.clone()).unwrap()).is_err());
        remove(root, &item).unwrap();
        assert!(records(root).unwrap().is_empty());
        assert!(source.exists());
    }

    #[test]
    fn interrupted_withdrawal_cleans_private_copy_without_restoring_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        records(root).unwrap();
        let item = import(root, ID, "one.txt", &b"payload"[..]).unwrap();
        let model = load(root, "Phone").unwrap();
        assert_eq!(model.draft.files.len(), 1);
        persistence::withdraw(&model.db, ID).unwrap();
        drop(model);
        assert!(item.path.is_file());
        let reopened = load(root, "Phone").unwrap();
        assert!(reopened.draft.files.is_empty());
        assert!(!item.path.exists());
        assert!(persistence::cleanup(&reopened.db).unwrap().is_empty());
    }

    #[test]
    fn incoming_shares_resume_without_overwriting_or_traversing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        records(root).unwrap();
        let inbox = root.join("sharehub");
        fs::create_dir(&inbox).unwrap();
        fs::write(inbox.join(ID), "ok").unwrap();
        let manifest = inbox.join("mercury-import.json");
        let item = json!({"id":ID,"name":"book.txt","file":ID,"kind":"file"});
        save(
            manifest.clone(),
            &json!({"items":[item,item,{"id":ID,"file":"../unsafe","kind":"file","name":"bad"}]}),
        )
        .unwrap();
        assert!(consume_shares(root).is_err());
        assert!(!manifest.exists());
        assert_eq!(records(root).unwrap().len(), 1);
        let missing = "a".repeat(32);
        save(
            manifest.clone(),
            &json!({"items":[{"id":missing,"file":missing,"name":"gone","kind":"file"}]}),
        )
        .unwrap();
        assert!(consume_shares(root).is_err());
        assert!(!manifest.exists());
        assert_eq!(fs::read(&records(root).unwrap()[0].path).unwrap(), b"ok");
    }

    #[test]
    fn sqlite_receipts_survive_restart_without_exposing_uris() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut m = load(root, &"手机".repeat(20)).unwrap();
        assert_eq!(m.draft.name.len(), 48);
        m.published(
            mercury_core::Publication {
                name: "one.txt".into(),
                size: 1,
                uri: "content://private".into(),
            },
            "PC",
        );
        let mut reopened = load(root, "fallback").unwrap();
        assert_eq!(reopened.draft.name, m.draft.name);
        assert!(!reopened.snapshot().to_string().contains("content://"));
        assert!(reopened.history[0]["shareable"] == true);
        super::super::persistence::clear(&m.db).unwrap();
        assert!(load(root, "fallback").unwrap().history.is_empty());
    }
}
