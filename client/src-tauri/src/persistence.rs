//! Typed columns for durable client state. UI-only JSON is assembled on read.
use super::{Draft, Item, SqliteStore, Value, io, json};
use mercury_core::database::sql::{self, params};
use std::path::PathBuf;

fn read_item(r: &sql::Row<'_>) -> sql::Result<Item> {
    Ok(Item {
        id: r.get(0)?,
        path: PathBuf::from(r.get::<_, String>(1)?),
        name: r.get(2)?,
        size: r.get(3)?,
        modified: r.get(4)?,
    })
}

pub(super) fn draft(db: &SqliteStore, fallback: String) -> io::Result<Draft> {
    let name = match db.get::<String>("device_name")?.filter(|n| super::valid(n)) {
        Some(name) => name,
        None => {
            db.set("device_name", &fallback)?;
            fallback
        }
    };
    let files = db.read(|db| {
        db.prepare("SELECT item_id,path,name,size,modified FROM draft ORDER BY position")?
            .query_map([], read_item)?
            .collect()
    })?;
    Ok(Draft { name, files })
}

pub(super) fn save_draft(db: &SqliteStore, draft: &Draft) -> io::Result<()> {
    db.write(|tx| {
        tx.execute(
            "INSERT OR REPLACE INTO settings VALUES('device_name',?1)",
            [&draft.name],
        )?;
        tx.execute("DELETE FROM draft", [])?;
        let mut insert = tx.prepare(
            "INSERT INTO draft(position,item_id,path,name,size,modified) VALUES(?,?,?,?,?,?)",
        )?;
        for (index, item) in draft.files.iter().enumerate() {
            let path = item
                .path
                .to_str()
                .ok_or(sql::Error::InvalidPath(item.path.clone()))?;
            insert.execute(params![
                index,
                item.id,
                path,
                item.name,
                item.size,
                item.modified
            ])?;
        }
        // A suppressed receipt is only needed while a stale draft can still be restored.
        #[cfg(windows)]
        tx.execute(
            "DELETE FROM outbox_cleanup WHERE item_id NOT IN (SELECT item_id FROM draft)",
            [],
        )?;
        Ok(())
    })
}

pub(super) fn history(db: &SqliteStore) -> io::Result<Vec<Value>> {
    db.read(|db| {
        db.prepare(
            "SELECT item_id,time,name,size,peer,incoming,status,
            stored_path,stamp,uri,deletable,shareable,folder FROM transfers ORDER BY receipt DESC",
        )?
        .query_map([], |r| {
            let mut value = json!({
                "id":r.get::<_,String>(0)?, "time":r.get::<_,u64>(1)?,
                "name":r.get::<_,String>(2)?, "size":r.get::<_,u64>(3)?,
                "peer":r.get::<_,String>(4)?, "incoming":r.get::<_,bool>(5)?,
                "status":r.get::<_,String>(6)?
            });
            for (key, i) in [("storedPath", 7), ("stamp", 8), ("uri", 9)] {
                if let Some(s) = r.get::<_, Option<String>>(i)? {
                    value[key] = s.into();
                }
            }
            for (key, i) in [("deletable", 10), ("shareable", 11), ("folder", 12)] {
                if let Some(b) = r.get::<_, Option<bool>>(i)? {
                    value[key] = b.into();
                }
            }
            if value["folder"] == true
                && value["deletable"] == false
                && value["shareable"] == false
                && value["status"] == "received"
            {
                value["directory"] = true.into();
            }
            Ok(value)
        })?
        .collect()
    })
}

pub(super) fn cleanup(db: &SqliteStore) -> io::Result<std::collections::HashSet<String>> {
    db.read(|conn| {
        conn.prepare("SELECT item_id FROM outbox_cleanup")?
            .query_map([], |row| row.get(0))?
            .collect()
    })
}

#[cfg(any(test, target_os = "android"))]
pub(super) fn cleanup_items(
    db: &SqliteStore,
) -> io::Result<std::collections::BTreeMap<String, Item>> {
    db.read(|conn| {
        conn.prepare("SELECT item_id,path,name,size,modified FROM outbox_payloads")?
            .query_map([], |r| {
                let item = read_item(r)?;
                Ok((item.id.clone(), item))
            })?
            .collect()
    })
}

fn stage_cleanup(tx: &sql::Transaction<'_>, item: &str) -> sql::Result<()> {
    tx.execute("INSERT OR IGNORE INTO outbox_cleanup VALUES(?)", [item])?;
    // Folder item IDs do not encode their staging path. Record it before retiring
    // the draft, so a restart only removes the specific copy we handed off.
    #[cfg(any(test, target_os = "android"))]
    tx.execute(
        "INSERT OR IGNORE INTO outbox_payloads
         SELECT item_id,path,name,size,modified FROM draft WHERE item_id=?",
        [item],
    )?;
    Ok(())
}

#[cfg(any(test, target_os = "android"))]
pub(super) fn withdraw(db: &SqliteStore, item: &str) -> io::Result<()> {
    db.write(|tx| {
        stage_cleanup(tx, item)?;
        tx.execute("DELETE FROM draft WHERE item_id=?", [item])?;
        Ok(())
    })
}

pub(super) enum Completion<'a> {
    Sent(&'a str),
    Suppress(&'a str),
}

pub(super) fn append(
    db: &SqliteStore,
    row: &Value,
    completed: Option<Completion<'_>>,
) -> io::Result<()> {
    db.write(|tx| {
        tx.execute(
            "INSERT INTO transfers(item_id,time,name,size,peer,incoming,status,
            stored_path,stamp,uri,deletable,shareable,folder) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                row["id"].as_str(),
                row["time"].as_u64(),
                row["name"].as_str(),
                row["size"].as_u64(),
                row["peer"].as_str(),
                row["incoming"].as_bool(),
                row["status"].as_str(),
                row["storedPath"].as_str(),
                row["stamp"].as_str(),
                row["uri"].as_str(),
                row["deletable"].as_bool(),
                row["shareable"].as_bool(),
                row["folder"].as_bool()
            ],
        )?;
        match completed {
            Some(Completion::Sent(item)) => {
                #[cfg(target_os = "android")]
                stage_cleanup(tx, item)?;
                tx.execute("DELETE FROM draft WHERE item_id=?", [item])?;
            }
            Some(Completion::Suppress(item)) => stage_cleanup(tx, item)?,
            None => (),
        }
        Ok(())
    })
}

pub(super) fn prepare_delete(db: &SqliteStore, id: &str) -> io::Result<()> {
    db.write(|tx| {
        if tx.execute(
            "UPDATE transfers SET deleting=1 WHERE item_id=? AND incoming=1 AND deletable=1",
            [id],
        )? != 1
        {
            return Err(sql::Error::QueryReturnedNoRows);
        }
        Ok(())
    })
}

pub(super) fn mark_deleted(db: &SqliteStore, id: &str) -> io::Result<()> {
    db.write(|tx| {
        if tx.execute("UPDATE transfers SET status='deleted', deleting=0, stamp=NULL, uri=NULL, shareable=NULL, deletable=0
            WHERE item_id=? AND incoming=1 AND deleting=1", [id])? != 1 {
            return Err(sql::Error::QueryReturnedNoRows);
        }
        Ok(())
    })
}

pub(super) fn clear(db: &SqliteStore) -> io::Result<()> {
    db.write(|tx| tx.execute("DELETE FROM transfers", []).map(drop))
}
