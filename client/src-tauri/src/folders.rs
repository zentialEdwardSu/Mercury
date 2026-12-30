//! Paths never come from a remote WebView. Android imports a private copy
//! through the system tree picker. Only relative names enter the manifest.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::Write;

impl Item {
    pub fn display_name(&self) -> &str {
        self.name
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default()
    }
}

fn walk(path: PathBuf, prefix: &str, items: &mut Vec<Item>) -> Result<()> {
    if items.len() >= 10000 || prefix.matches('/').count() >= 32 {
        return Err("too_large".into());
    }
    let meta = path.symlink_metadata().map_err(err)?;
    if meta.is_symlink() || !path.is_absolute() {
        return Err("select_local".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err("select_local".into());
        }
    }
    let leaf = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("filename_invalid")?;
    let name = format!(
        "{}{}",
        prefix,
        mercury_core::book::canonical(leaf, false).map_err(err)?
    );
    if name.len() + usize::from(meta.is_dir()) > 2048 {
        return Err("too_large".into());
    }
    if meta.is_file() {
        items.push(Item {
            id: id(),
            path,
            name,
            size: meta.len(),
            modified: modified(&meta),
        });
    } else if meta.is_dir() {
        let mut paths = fs::read_dir(&path)
            .map_err(err)?
            .take(10001)
            .map(|e| e.map(|f| f.path()).map_err(err))
            .collect::<Result<Vec<_>>>()?;
        if paths.len() > 10000 {
            return Err("too_large".into());
        }
        paths.sort();
        let name = format!("{name}/");
        if paths.is_empty() {
            items.push(Item {
                id: id(),
                path,
                name,
                size: 0,
                modified: modified(&meta),
            });
            return Ok(());
        }
        for child in paths {
            walk(child, &name, items)?;
        }
    } else {
        return Err("select_local".into());
    }
    Ok(())
}
pub(super) fn expand(paths: Vec<PathBuf>) -> Result<Vec<Item>> {
    let mut files = Vec::new();
    for path in paths {
        walk(path, "", &mut files)?;
    }
    Ok(files)
}

#[cfg(target_os = "android")]
pub(super) fn pick(app: &tauri::AppHandle, host: &Host) -> Result<()> {
    let result = android::call(app, "folderPick", json!({}))?;
    let Some(path) = result["path"].as_str() else {
        return Ok(());
    };
    let path = PathBuf::from(path).canonicalize().map_err(err)?;
    let base = host.shared.lock().unwrap().root.join("mercury-folders");
    if path.parent().and_then(Path::parent) != Some(&base) {
        return Err("invalid_source".into());
    }
    let files = expand(vec![path])?;
    let mut m = host.shared.lock().unwrap();
    m.draft(|d| d.files.extend(files))?;
    m.notify_view();
    Ok(())
}

// Validate clipboard images before staging, without keeping a thumbnail in the model.
fn validate_png(bytes: &[u8]) -> Result<()> {
    if bytes.len() > 32 * 1024 * 1024 {
        return Err("too_large".into());
    }
    let mut reader =
        image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| "invalid_source")?;
    Ok(())
}

impl Model {
    pub fn add_content(&mut self, data: &Value) -> Result<()> {
        let item_id = match data["importId"].as_str() {
            Some(v) if valid_id(v) => v.to_owned(),
            Some(_) => return Err("file_id_invalid".into()),
            None => mercury_core::random_id(),
        };
        if self.draft.files.iter().any(|f| f.id == item_id) {
            return Ok(());
        }
        let (name, bytes) = if let Some(text) = data["text"].as_str() {
            if text.trim().is_empty() || text.len() > 1024 * 1024 {
                return Err("too_large".into());
            }
            let prefix = if text.starts_with("https://") || text.starts_with("http://") {
                "Link"
            } else {
                "Text"
            };
            (
                format!("{prefix}-{}.txt", millis()),
                text.as_bytes().to_vec(),
            )
        } else {
            let encoded = data["image"]
                .as_str()
                .and_then(|s| s.strip_prefix("data:image/png;base64,"))
                .ok_or("invalid_source")?;
            if encoded.len() > 44 * 1024 * 1024 {
                return Err("too_large".into());
            }
            let bytes = STANDARD.decode(encoded).map_err(|_| "invalid_source")?;
            validate_png(&bytes)?;
            (format!("Image-{}.png", millis()), bytes)
        };
        let base = self.root.join("mercury-outbox");
        fs::create_dir_all(&base).map_err(err)?;
        let dir = base.join(&item_id);
        if data["importId"].is_string() && dir.is_dir() {
            return Ok(());
        }
        let scratch = tempfile::Builder::new()
            .prefix("import-")
            .tempdir_in(&base)
            .map_err(err)?;
        let mut f = fs::File::create_new(scratch.path().join(&name)).map_err(err)?;
        f.write_all(&bytes).map_err(err)?;
        f.sync_all().map_err(err)?;
        drop(f);
        fs::rename(scratch.path(), &dir).map_err(err)?;
        let mut item = Item::new(dir.join(name))?;
        item.id = item_id;
        self.draft(|d| d.files.push(item))
    }
}

impl Model {
    pub(super) fn defer_cleanup(&mut self, item: Item) {
        if item.path.starts_with(self.root.join("mercury-outbox"))
            || item.path.starts_with(self.root.join("mercury-folders"))
        {
            self.deferred.insert(item.id.clone(), item);
        }
    }
    /// Receipt persistence can retire the draft immediately. Staged data
    /// remains referenced until the last active, queued or retrying task exits.
    pub(super) fn collect_payloads(&mut self) {
        if self.deferred.is_empty() {
            return;
        }
        let held: std::collections::BTreeSet<_> = self
            .operations()
            .filter(|o| o.busy || o.reconnect.is_some())
            .flat_map(|o| o.selection.iter().map(|f| f.id.clone()))
            .collect();
        self.deferred.retain(|id, item| {
            if held.contains(id) {
                return true;
            }
            #[cfg(target_os = "android")]
            if outbox::finish_cleanup(&self.db, &self.root, item).is_err() {
                self.error = Some("cleanup_pending".into());
            }
            #[cfg(windows)]
            {
                let dir = self.root.join("mercury-outbox").join(id);
                if valid_id(id)
                    && item.path.parent() == Some(&dir)
                    && dir.symlink_metadata().is_ok_and(|m| m.is_dir())
                    && item.path.symlink_metadata().is_ok_and(|m| m.is_file())
                {
                    if fs::remove_file(&item.path).is_err() {
                        self.error = Some("cleanup_pending".into());
                    }
                    let _ = fs::remove_dir(dir);
                }
            }
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_drafts_are_validated_and_only_expose_metadata() {
        let root = tempfile::tempdir().unwrap();
        let mut model = Model::load(root.path()).unwrap();
        let png = |data: &[u8]| json!({"image": format!("data:image/png;base64,{}", STANDARD.encode(data))});
        assert!(model.add_content(&png(b"\x89PNG\r\n\x1a\n")).is_err());
        assert!(model.draft.files.is_empty());
        model
            .add_content(&json!({"text": "private clipboard content"}))
            .unwrap();
        let mut buf = io::Cursor::new(Vec::new());
        image::RgbaImage::new(1, 1)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        model.add_content(&png(buf.get_ref())).unwrap();
        let snapshot = model.snapshot();
        let files = snapshot["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|f| f.get("preview").is_none()));
        assert!(!snapshot.to_string().contains("private clipboard content"));
        assert_eq!(
            fs::read(&model.draft.files[1].path).unwrap(),
            *buf.get_ref()
        );
    }
}
