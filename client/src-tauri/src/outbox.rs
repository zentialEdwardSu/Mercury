//! Android keeps a durable copy per item. The directory layout is also the
//! upgrade format used by the original Android client.
use super::{Item, Model, Result, err, save};
use serde::Deserialize;
use serde_json::{Value, json};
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
        return Err("待发文件位置无效".into());
    }
    fs::remove_file(&item.path).map_err(err)?;
    let _ = fs::remove_dir(dir);
    Ok(())
}

pub fn import(root: &Path, id: &str, name: &str, mut source: impl Read) -> Result<Item> {
    let safe = demo_core::book::canonical(name, false).map_err(|_| "文件名无效")?;
    if !valid_id(id) {
        return Err("文件标识无效".into());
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
    let mut retry = Vec::new();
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
            demo_core::book::canonical(entry["name"].as_str().unwrap_or_default(), false)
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
                _ => retry.push(entry),
            }
        }
    }
    if !retry.is_empty() {
        save(manifest, &json!({"items":retry}))?;
        return Err("部分分享文件导入失败".into());
    }
    fs::remove_file(manifest).map_err(err)?;
    if invalid {
        return Err("部分分享文件无效或已丢失".into());
    }
    Ok(())
}

fn device_name(name: &str) -> String {
    let mut text = String::new();
    for ch in name
        .trim()
        .chars()
        .filter(|&c| !demo_core::book::invisible(c))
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

/// Read Android's pre-Rust settings and SQLite rows only once. The marker is
/// written last so interrupted upgrades are retryable, including empty history.
pub fn load(root: &Path, legacy: Value) -> Result<Model> {
    let fallback = device_name(legacy["name"].as_str().unwrap_or("Android"));
    let mut m = Model::load_named(root, fallback).map_err(err)?;
    m.draft.files = records(root)?;
    let marker = root.join("mercury-migrated.json");
    if !marker.exists() {
        if let Some(names) = legacy["labels"].as_object() {
            for (id, label) in names {
                if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                    m.preferences.entry(id.clone()).or_default().broadcast =
                        label.as_str().unwrap_or_default().into();
                }
            }
        }
        if let Some(settings) = legacy["settings"].as_object() {
            for (key, value) in settings {
                if let Some(id) = key.strip_prefix("auto-receive:")
                    && id.len() == 64
                    && id.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    m.preferences.entry(id.into()).or_default().automatic = value == true;
                }
            }
        }
        if let Some(rows) = legacy["history"].as_array() {
            m.history=rows.iter().map(|r|{
                let incoming=r["direction"]=="接收";
                let available=incoming && r["result"]=="已接收" && r["uri"].is_string();
                json!({"id":r["id"], "time":r["time"], "name":r["name"],"size":r["size"],"peer":r["peer"],
                    "incoming":incoming,"status":r["result"],"uri":r["uri"],"shareable":available,"deletable":available})
            }).collect();
        }
        m.persist_prefs()?;
        m.rewrite_history()?;
        save(marker, &true)?;
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn migration_does_not_restore_cleared_history_or_expose_uris() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let peer = "a".repeat(64);
        let key = format!("auto-receive:{peer}");
        let legacy = json!({"name":"手机".repeat(20),"labels":{peer.clone():"PC"},"settings":{key:true},
        "history":[{"id":ID,"direction":"接收","result":"已接收","uri":"content://private","name":"one.txt","size":1}]});
        let mut m = load(root, legacy.clone()).unwrap();
        assert_eq!(m.draft.name.len(), 48);
        assert!(m.preferences[&peer].automatic);
        assert_eq!(m.preferences[&peer].broadcast, "PC");
        assert!(!m.snapshot().to_string().contains("content://"));
        assert!(m.history[0]["shareable"] == true);
        m.history.clear();
        m.rewrite_history().unwrap();
        assert!(load(root, legacy).unwrap().history.is_empty());
    }
}
