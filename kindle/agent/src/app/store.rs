//! Mercury writes its own SQLite store directly. The reader's CLI is only
//! used for read-only inspection of native Kindle document databases.
use super::{HOME, aliases};
use mercury_core::database::{
    DeviceStore, SqliteStore,
    sql::{self, params},
};
use serde_json::Value;
use std::sync::OnceLock;
use std::{
    fmt::Write as _,
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
};

pub(super) struct Transfer {
    pub name: String,
    pub size: u64,
    pub peer: String,
    pub received: bool,
}

pub(super) fn literal(text: &str) -> String {
    let mut out = String::from("CAST(X'");
    for byte in text.bytes() {
        write!(&mut out, "{byte:02x}").unwrap();
    }
    out.push_str("' AS TEXT)");
    out
}

pub(super) fn sqlite(path: &Path, sql: &str) -> io::Result<String> {
    use std::{
        thread,
        time::{Duration, Instant},
    };
    const LIMIT: u64 = 4 * 1024 * 1024;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut cmd = Command::new("/usr/bin/sqlite3")
        .args([
            "-readonly",
            "-batch",
            "-bail",
            "-noheader",
            "-init",
            "/dev/null",
            "--",
        ])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = cmd.stdin.take().unwrap();
    let output = cmd.stdout.take().unwrap();
    // Drain both pipes independently of the deadline, including a blocked writer.
    thread::scope(|scope| {
        let writer = scope.spawn(move || writeln!(input, ".timeout 2000\n{sql}"));
        let reader = scope.spawn(move || {
            let mut bytes = Vec::new();
            output.take(LIMIT + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > LIMIT {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            String::from_utf8(bytes).map_err(io::Error::other)
        });
        let status = loop {
            match cmd.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                other => {
                    let _ = cmd.kill();
                    let _ = cmd.wait();
                    return Err(other
                        .err()
                        .unwrap_or_else(|| io::ErrorKind::TimedOut.into()));
                }
            }
        };
        writer
            .join()
            .map_err(|_| io::Error::other("sqlite input"))??;
        let text = reader
            .join()
            .map_err(|_| io::Error::other("sqlite output"))??;
        if !status.success() {
            return Err(io::Error::other("history unavailable"));
        }
        Ok(text)
    })
}

static DB: OnceLock<SqliteStore> = OnceLock::new();

pub(super) fn init() -> io::Result<()> {
    if DB.get().is_none() {
        let db = SqliteStore::open(Path::new(HOME))?;
        db.reconcile_deletions("deleted", |name| {
            let dir = Path::new(super::INBOX);
            if Path::new(name).file_name()? != name || !dir.symlink_metadata().ok()?.is_dir() {
                return None;
            }
            mercury_core::database::file_exists(&dir.join(name))
        })?;
        let _ = DB.set(db);
    }
    Ok(())
}

pub(super) fn db() -> &'static SqliteStore {
    DB.get()
        .expect("Mercury initializes storage before opening the agent")
}

pub(super) fn language() -> io::Result<crate::preferences::Language> {
    db().get::<String>("language")?
        .map(|s| serde_json::from_value(Value::String(s)).map_err(io::Error::other))
        .transpose()
        .map(Option::unwrap_or_default)
}

pub(super) fn save_language(language: crate::preferences::Language) -> io::Result<()> {
    let value = serde_json::to_value(language)?;
    db().set(
        "language",
        value.as_str().ok_or(io::ErrorKind::InvalidData)?,
    )
}

pub(super) fn overlay_enabled() -> io::Result<bool> {
    Ok(db().get("share_button")?.unwrap_or(super::DISTRIBUTION))
}
pub(super) fn set_overlay(enabled: bool) -> io::Result<()> {
    set_preference("share_button", enabled)
}

pub(super) fn set_preference(key: &str, enabled: bool) -> io::Result<()> {
    db().set(key, enabled)
}

pub(super) fn services() -> io::Result<super::services::Services> {
    Ok(super::services::Services {
        wifi: db().get("standby_wifi")?.unwrap_or(true),
        bluetooth: db().get("standby_bluetooth")?.unwrap_or(true),
        export: db().get("export")?.unwrap_or(true),
    })
}

pub(super) fn automatic() -> io::Result<std::collections::BTreeSet<String>> {
    Ok(db()
        .devices()?
        .into_iter()
        .filter_map(|(peer, device)| {
            (device.automatic && aliases::parse(&peer).is_some()).then_some(peer)
        })
        .collect())
}
pub(super) fn set_auto(peer: &str, enable: bool) -> io::Result<()> {
    db().write(|tx| {
        tx.execute(
            "INSERT INTO devices(peer,automatic) VALUES(?,?)
        ON CONFLICT(peer) DO UPDATE SET automatic=excluded.automatic",
            params![peer, enable],
        )
        .map(drop)
    })
}

fn insert(
    tx: &sql::Transaction<'_>,
    t: &Transfer,
    result: &str,
    stamp: Option<&str>,
) -> sql::Result<()> {
    tx.execute(
        "INSERT INTO transfers(time,name,size,peer,incoming,status,stamp)
        VALUES(unixepoch(),?,?,?,?,?,?)",
        params![t.name, t.size, t.peer, t.received, result, stamp],
    )?;
    Ok(())
}

pub(super) fn append(t: Transfer, result: &str) -> io::Result<()> {
    let stamp = (t.received && result == "saved")
        .then(|| fingerprint(Path::new(super::INBOX), &t.name, t.size).ok())
        .flatten();
    db().write(|tx| insert(tx, &t, result, stamp.as_deref()))
}

// Only advance the in-memory queue after both writes commit.
pub(super) fn sent(
    db: &SqliteStore,
    draft: &mut crate::documents::Draft,
    transfer: &Transfer,
) -> io::Result<()> {
    let (first, remaining) = draft
        .items
        .split_first()
        .ok_or(io::ErrorKind::InvalidInput)?;
    if first.name != transfer.name || transfer.received {
        return Err(io::ErrorKind::InvalidData.into());
    }
    db.write(|tx| {
        insert(tx, transfer, "sent", None)?;
        crate::documents::Draft::write(tx, remaining)
    })?;
    draft.items.remove(0);
    draft.revision += 1;
    Ok(())
}
fn fingerprint(dir: &Path, name: &str, size: u64) -> io::Result<String> {
    let path = Path::new(name);
    if path.file_name() != Some(path.as_os_str()) || !dir.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let meta = dir.join(path).symlink_metadata()?;
    if !meta.is_file() || meta.len() != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(format!("{:?}", meta.modified()?))
}

pub(super) fn delete_received(receipt: u64) -> io::Result<()> {
    let (name,size,stamp):(String,u64,String)=db().read(|db| db.query_row(
        "SELECT name,size,stamp FROM transfers WHERE receipt=? AND incoming=1 AND status='saved' AND stamp IS NOT NULL",
        [receipt],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))))?;
    let dir = Path::new(super::INBOX);
    crate::documents::Inbox::remove_receipt(dir, &name, |_, current_size, current_stamp| {
        if current_size != size || current_stamp != stamp {
            return Err(io::ErrorKind::InvalidData.into());
        }
        prepare_delete(&name, size, &stamp)
    })?;
    mark_deleted(&name, size, &stamp)
}

pub(super) fn prepare_delete(name: &str, size: u64, stamp: &str) -> io::Result<()> {
    db().write(|tx| {
        tx.execute(
            "UPDATE transfers SET deleting=1
        WHERE incoming=1 AND status='saved' AND name=? AND size=? AND stamp=?",
            params![name, size, stamp],
        )
        .map(drop)
    })
}

pub(super) fn mark_deleted(name: &str, size: u64, stamp: &str) -> io::Result<()> {
    db().write(|tx| {
        tx.execute(
            "UPDATE transfers SET status='deleted',stamp=NULL,deleting=0
        WHERE deleting=1 AND name=? AND size=? AND stamp=?",
            params![name, size, stamp],
        )
        .map(drop)
    })
}

pub(super) fn clear() -> io::Result<()> {
    db().write(|tx| tx.execute("DELETE FROM transfers", []).map(drop))
}
pub(super) const HISTORY_ROWS: usize = 15;
pub(super) fn page(page: usize) -> io::Result<(usize, Vec<Value>)> {
    let skip = page
        .checked_mul(HISTORY_ROWS)
        .ok_or(io::ErrorKind::InvalidInput)?;
    db().read(|db| {
        let tx=db.unchecked_transaction()?;
        let count:usize=tx.query_row("SELECT count(*) FROM transfers",[],|r|r.get(0))?;
        let rows=tx.prepare("SELECT CASE WHEN stamp IS NULL THEN 0 ELSE receipt END,
            name,size,peer,incoming,time,status FROM transfers ORDER BY receipt DESC LIMIT ? OFFSET ?")?
            .query_map(params![HISTORY_ROWS,skip],|r|Ok(serde_json::json!({
                "receipt":r.get::<_,u64>(0)?,"name":r.get::<_,String>(1)?,"size":r.get::<_,u64>(2)?,
                "peer":r.get::<_,String>(3)?,"received":r.get::<_,bool>(4)?,
                "time":r.get::<_,u64>(5)?,"result":r.get::<_,String>(6)?
            })))?.collect::<sql::Result<Vec<_>>>()?;
        tx.commit()?;
        Ok((count.div_ceil(HISTORY_ROWS).max(1), rows))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sent_receipt_and_selection_roll_back_together() {
        use crate::documents::{Browser, Draft};
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("book.txt"), b"test").unwrap();
        let mut browser = Browser::open(root.path()).unwrap();
        let row = browser.page(0).unwrap().rows[0].id;
        let db = SqliteStore::open(state.path()).unwrap();
        let mut draft = Draft::load(&db).unwrap();
        draft.toggle(&db, &browser, row).unwrap();
        let revision = draft.revision;
        let transfer = Transfer {
            name: "book.txt".into(),
            size: 4,
            peer: "Phone".into(),
            received: false,
        };
        db.write(|tx| {
            tx.execute_batch(
                "CREATE TEMP TRIGGER fail_remove BEFORE DELETE ON draft
            BEGIN SELECT RAISE(ABORT,'busy'); END;",
            )
        })
        .unwrap();
        assert!(sent(&db, &mut draft, &transfer).is_err());
        assert_eq!(draft.revision, revision);
        assert_eq!(draft.items.len(), 1);
        drop(db);
        let db = SqliteStore::open(state.path()).unwrap();
        let mut draft = Draft::load(&db).unwrap();
        let count = || {
            db.read(|c| {
                c.query_row("SELECT count(*) FROM transfers", [], |r| {
                    r.get::<_, usize>(0)
                })
            })
            .unwrap()
        };
        assert_eq!(count(), 0);
        assert_eq!(draft.items.len(), 1);
        sent(&db, &mut draft, &transfer).unwrap();
        assert_eq!(count(), 1);
        assert!(draft.items.is_empty());
        assert!(Draft::load(&db).unwrap().items.is_empty());
    }

    #[test]
    #[ignore]
    fn device_history() {
        assert!(
            std::env::current_dir()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mercury-test.")
        );
        init().unwrap();
        assert_eq!(overlay_enabled().unwrap(), crate::app::DISTRIBUTION);
        set_overlay(false).unwrap();
        init().unwrap();
        let id = "11".repeat(32);
        set_auto(&id, true).unwrap();
        let name = "测试' ; --.txt";
        assert!(services().unwrap().export);
        set_preference("standby_wifi", false).unwrap();
        set_preference("export", false).unwrap();
        init().unwrap();
        let prefs = services().unwrap();
        assert!(!prefs.export && !prefs.wifi && prefs.bluetooth);
        for i in 0..(HISTORY_ROWS + 2) {
            append(
                Transfer {
                    name: name.into(),
                    size: 1 << 30,
                    peer: "fixture".into(),
                    received: i % 2 == 0,
                },
                "saved",
            )
            .unwrap()
        }
        let (pages, recent) = page(0).unwrap();
        assert_eq!(pages, 2);
        assert_eq!(recent.len(), HISTORY_ROWS);
        assert_eq!(recent[0]["name"], name);
        assert_eq!(recent[0]["received"], true);
        assert_eq!(page(1).unwrap().1.len(), 2);
        clear().unwrap();
        assert!(page(0).unwrap().1.is_empty());
        assert!(!overlay_enabled().unwrap());
        set_overlay(true).unwrap();
        assert!(overlay_enabled().unwrap());
        assert!(automatic().unwrap().contains(&id));
        set_auto(&id, false).unwrap();
        assert!(automatic().unwrap().is_empty());
    }
}
