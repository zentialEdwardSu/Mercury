//! Local application metadata. The transport SDK owns identities and credentials.
use peer_runtime::PeerId;
pub use rusqlite as sql;
use sql::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params};
use std::{
    collections::BTreeMap,
    io,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceSettings {
    pub broadcast: String,
    pub platform: String,
    pub automatic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    Pending,
    Confirmed,
}

/// One store per application profile. The last operation atomically forgets
/// the preferences and the confirmed request after SDK revocation succeeds.
pub trait DeviceStore: Send + Sync {
    fn devices(&self) -> io::Result<BTreeMap<String, DeviceSettings>>;
    fn put_device(&self, id: &str, device: &DeviceSettings) -> io::Result<()>;
    fn removals(&self) -> io::Result<BTreeMap<PeerId, Removal>>;
    fn request_removal(&self, id: PeerId) -> io::Result<()>;
    fn confirm_removal(&self, id: PeerId) -> io::Result<()>;
    fn finish_removal(&self, id: PeerId) -> io::Result<()>;
}

#[derive(Clone)]
pub struct SqliteStore(Arc<Mutex<Connection>>);

impl SqliteStore {
    pub fn open(root: &Path) -> io::Result<Self> {
        let path = root.join("mercury.sqlite");
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Create privately even when the process has a permissive umask.
            // Never open then close an existing SQLite file outside SQLite.
            // Closing a second fd can release this process's POSIX record locks.
            match std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&path)
            {
                Ok(_) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    if !path.symlink_metadata()?.is_file() {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                }
                Err(e) => return Err(e),
            }
        }
        #[cfg(windows)]
        match path.symlink_metadata() {
            Ok(m) if !m.is_file() || crate::storage::is_link(&m) => {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let db = Connection::open_with_flags(
            path,
            OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(io::Error::other)?;
        db.busy_timeout(Duration::from_secs(3))
            .map_err(io::Error::other)?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;
            BEGIN;
            CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value ANY NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS devices(
                peer TEXT PRIMARY KEY, broadcast TEXT NOT NULL DEFAULT '',
                platform TEXT NOT NULL DEFAULT '', automatic INTEGER NOT NULL DEFAULT 0 CHECK(automatic IN (0,1))
            ) STRICT;
            CREATE TABLE IF NOT EXISTS removals(
                peer BLOB PRIMARY KEY CHECK(length(peer)=32),
                confirmed INTEGER NOT NULL DEFAULT 0 CHECK(confirmed IN (0,1))
            ) STRICT;
            CREATE TABLE IF NOT EXISTS draft(
                position INTEGER PRIMARY KEY, item_id TEXT UNIQUE, path TEXT NOT NULL,
                name TEXT NOT NULL, size INTEGER NOT NULL, modified INTEGER NOT NULL,
                device INTEGER, inode INTEGER, nanos INTEGER
            ) STRICT;
            CREATE TABLE IF NOT EXISTS transfers(
                receipt INTEGER PRIMARY KEY, item_id TEXT UNIQUE, time INTEGER NOT NULL,
                name TEXT NOT NULL, size INTEGER NOT NULL, peer TEXT NOT NULL,
                incoming INTEGER NOT NULL, status TEXT NOT NULL,
                deleting INTEGER NOT NULL DEFAULT 0 CHECK(deleting IN (0,1)),
                stored_path TEXT, stamp TEXT, uri TEXT, deletable INTEGER, shareable INTEGER, folder INTEGER
            ) STRICT;
            CREATE TABLE IF NOT EXISTS outbox_cleanup(item_id TEXT PRIMARY KEY) STRICT;
            CREATE TABLE IF NOT EXISTS outbox_payloads(
                item_id TEXT PRIMARY KEY REFERENCES outbox_cleanup(item_id) ON DELETE CASCADE,
                path TEXT NOT NULL, name TEXT NOT NULL, size INTEGER NOT NULL, modified INTEGER NOT NULL
            ) STRICT;
            CREATE TABLE IF NOT EXISTS pending_downloads(uri TEXT PRIMARY KEY) STRICT;
            COMMIT;").map_err(io::Error::other)?;
        Ok(Self(Arc::new(Mutex::new(db))))
    }

    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> sql::Result<T>) -> io::Result<T> {
        let db = self
            .0
            .lock()
            .map_err(|_| io::Error::other("storage lock poisoned"))?;
        f(&db).map_err(io::Error::other)
    }

    pub fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> sql::Result<T>) -> io::Result<T> {
        let mut db = self
            .0
            .lock()
            .map_err(|_| io::Error::other("storage lock poisoned"))?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io::Error::other)?;
        let result = f(&tx).map_err(io::Error::other)?;
        tx.commit().map_err(io::Error::other)?;
        Ok(result)
    }

    /// Inspect interrupted file deletions without retrying an unlink. The name
    /// might now refer to another file. An inaccessible volume stays pending.
    pub fn reconcile_deletions(
        &self,
        deleted_status: &str,
        exists: impl Fn(&str) -> Option<bool>,
    ) -> io::Result<()> {
        let pending:Vec<(i64,String)> = self.read(|db|db.prepare(
            "SELECT receipt,coalesce(uri,stored_path,name) FROM transfers WHERE deleting=1 AND incoming=1")?
            .query_map([], |r|Ok((r.get(0)?,r.get(1)?)))?.collect())?;
        for (receipt, location) in pending {
            let Some(present) = exists(&location) else {
                continue;
            };
            self.write(|tx| {
                if present {
                    tx.execute("UPDATE transfers SET deleting=0 WHERE receipt=? AND deleting=1", [receipt])?;
                } else {
                    tx.execute("UPDATE transfers SET deleting=0,status=?,stamp=NULL,uri=NULL,shareable=NULL,deletable=0
                        WHERE receipt=? AND deleting=1",params![deleted_status,receipt])?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    pub fn get<T: sql::types::FromSql>(&self, key: &str) -> io::Result<Option<T>> {
        self.read(|db| {
            db.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()
        })
    }

    pub fn set(&self, key: &str, value: impl sql::ToSql) -> io::Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)",
                params![key, value],
            )?;
            Ok(())
        })
    }

    pub fn unset(&self, key: &str) -> io::Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM settings WHERE key=?1", [key])?;
            Ok(())
        })
    }
}

pub fn file_exists(path: &Path) -> Option<bool> {
    match path.symlink_metadata() {
        Ok(_) => Some(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound && path.parent()?.is_dir() => Some(false),
        Err(_) => None,
    }
}

impl DeviceStore for SqliteStore {
    fn devices(&self) -> io::Result<BTreeMap<String, DeviceSettings>> {
        self.read(|db| {
            db.prepare("SELECT peer,broadcast,platform,automatic FROM devices")?
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        DeviceSettings {
                            broadcast: r.get(1)?,
                            platform: r.get(2)?,
                            automatic: r.get(3)?,
                        },
                    ))
                })?
                .collect()
        })
    }

    fn put_device(&self, id: &str, device: &DeviceSettings) -> io::Result<()> {
        self.write(|tx| {
            tx.execute("INSERT OR REPLACE INTO devices(peer,broadcast,platform,automatic) VALUES(?1,?2,?3,?4)",
                params![id, device.broadcast, device.platform, device.automatic])?;
            Ok(())
        })
    }

    fn removals(&self) -> io::Result<BTreeMap<PeerId, Removal>> {
        self.read(|db| {
            db.prepare("SELECT peer,confirmed FROM removals")?
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        if r.get(1)? {
                            Removal::Confirmed
                        } else {
                            Removal::Pending
                        },
                    ))
                })?
                .collect()
        })
    }

    fn request_removal(&self, id: PeerId) -> io::Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO removals(peer) VALUES(?1) ON CONFLICT(peer) DO NOTHING",
                [id],
            )?;
            Ok(())
        })
    }

    fn confirm_removal(&self, id: PeerId) -> io::Result<()> {
        self.write(|tx| {
            if tx.execute("UPDATE removals SET confirmed=1 WHERE peer=?1", [id])? != 1 {
                return Err(sql::Error::QueryReturnedNoRows);
            }
            Ok(())
        })
    }

    fn finish_removal(&self, id: PeerId) -> io::Result<()> {
        self.write(|tx| {
            if tx.execute("DELETE FROM removals WHERE peer=?1 AND confirmed=1", [id])? != 1 {
                return Err(sql::Error::QueryReturnedNoRows);
            }
            tx.execute("DELETE FROM devices WHERE peer=?1", [hex::encode(id)])?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removal_rolls_back_and_retries_after_reopening() {
        let root = tempfile::tempdir().unwrap();
        let db = SqliteStore::open(root.path()).unwrap();
        let id = [7; 32];
        let peer = hex::encode(id);
        db.put_device(&peer, &DeviceSettings::default()).unwrap();
        assert!(db.confirm_removal(id).is_err());
        db.request_removal(id).unwrap();
        assert!(db.finish_removal(id).is_err());
        db.confirm_removal(id).unwrap();
        db.request_removal(id).unwrap();
        db.write(|tx| {
            tx.execute_batch(
                "CREATE TEMP TRIGGER fail_cleanup BEFORE DELETE ON devices
            BEGIN SELECT RAISE(ABORT,'cleanup failed'); END;",
            )
        })
        .unwrap();
        assert!(db.finish_removal(id).is_err());
        drop(db);
        let db = SqliteStore::open(root.path()).unwrap();
        assert_eq!(db.removals().unwrap()[&id], Removal::Confirmed);
        assert!(db.devices().unwrap().contains_key(&peer));
        db.finish_removal(id).unwrap();
        assert!(db.devices().unwrap().is_empty());
        assert!(db.removals().unwrap().is_empty());
    }
}
