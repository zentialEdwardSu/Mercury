//! Execute short transactions with the reader's SQLite binary. No shell, plaintext
//! filenames in argv or loaded database engine while Mercury is in standby.
use super::{HOME, aliases};
use serde_json::Value;
use std::{
    fmt::Write as _,
    io::{self, Write},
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

fn query(sql: &str) -> io::Result<String> {
    sqlite(&Path::new(HOME).join("mercury.sqlite"), sql, false)
}
pub(super) fn sqlite(path: &Path, sql: &str, readonly: bool) -> io::Result<String> {
    let mut sqlite = Command::new("/usr/bin/sqlite3");
    if readonly {
        sqlite.arg("-readonly");
    }
    let mut cmd = sqlite
        .args(["-batch", "-bail", "-noheader", "-init", "/dev/null"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let input = writeln!(cmd.stdin.take().unwrap(), ".timeout 2000\n{sql}");
    let out = cmd.wait_with_output()?;
    input?;
    if !out.status.success() {
        return Err(io::Error::other("history unavailable"));
    }
    String::from_utf8(out.stdout).map_err(io::Error::other)
}

pub(super) fn init() -> io::Result<()> {
    query(
        "CREATE TABLE IF NOT EXISTS preferences(key TEXT PRIMARY KEY, value INTEGER NOT NULL);
           CREATE TABLE IF NOT EXISTS automatic(peer TEXT PRIMARY KEY);
           CREATE TABLE IF NOT EXISTS saved_files(receipt INTEGER PRIMARY KEY, modified TEXT NOT NULL);
           CREATE TABLE IF NOT EXISTS history(id INTEGER PRIMARY KEY, name TEXT NOT NULL,
             size INTEGER NOT NULL, peer TEXT NOT NULL, received INTEGER NOT NULL,
             time INTEGER NOT NULL, result TEXT NOT NULL);",
    )
    .map(drop)
}
pub(super) fn overlay_enabled() -> io::Result<bool> {
    match query("SELECT value FROM preferences WHERE key='share_button';")?.trim() {
        "" | "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}
pub(super) fn set_overlay(enabled: bool) -> io::Result<()> {
    set_preference("share_button", enabled)
}

pub(super) fn set_preference(key: &str, enabled: bool) -> io::Result<()> {
    query(&format!(
        "INSERT OR REPLACE INTO preferences VALUES ({},{});",
        literal(key),
        u8::from(enabled)
    ))
    .map(drop)
}

pub(super) fn services() -> io::Result<super::services::Services> {
    let mut settings = super::services::Services {
        wifi: true,
        bluetooth: true,
        export: true,
    };
    for row in query("SELECT key, value FROM preferences WHERE key IN ('standby_wifi','standby_bluetooth','export');")?.lines() {
        let (key,value) = row.split_once('|').ok_or(io::ErrorKind::InvalidData)?;
        match key {
            "standby_wifi" => settings.wifi = value == "1",
            "standby_bluetooth" => settings.bluetooth = value == "1",
            "export" => settings.export = value == "1",
            _ => {}
        }
    }
    Ok(settings)
}

pub(super) fn automatic() -> io::Result<std::collections::BTreeSet<String>> {
    let rows = query("SELECT peer FROM automatic;")?;
    Ok(rows
        .lines()
        .filter(|s| aliases::parse(s).is_some())
        .map(str::to_owned)
        .collect())
}
pub(super) fn set_auto(peer: &str, enable: bool) -> io::Result<()> {
    let key = literal(peer);
    let sql = if enable {
        format!("INSERT OR IGNORE INTO automatic VALUES ({key});")
    } else {
        format!("DELETE FROM automatic WHERE peer={key};")
    };
    query(&sql).map(drop)
}
pub(super) fn append(t: Transfer, result: &str) -> io::Result<()> {
    let stamp = if t.received && result == "saved" {
        fingerprint(Path::new(super::INBOX), &t.name, t.size)
            .map(|s| {
                format!(
                    "INSERT OR REPLACE INTO saved_files VALUES(last_insert_rowid(),{});",
                    literal(&s)
                )
            })
            .unwrap_or_default()
    } else {
        String::new()
    };
    query(&format!(
        "BEGIN; INSERT INTO history(name,size,peer,received,time,result)
      VALUES ({},{},{},{},unixepoch(),{}); {stamp} COMMIT;",
        literal(&t.name),
        t.size,
        literal(&t.peer),
        u8::from(t.received),
        literal(result)
    ))
    .map(drop)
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
    let data = query(&format!(
        "SELECT json_array(name,size,modified) FROM history JOIN saved_files ON id=receipt WHERE id={receipt} AND received=1 AND result='saved';"
    ))?;
    let (name, size, stamp): (String, u64, String) = serde_json::from_str(&data)?;
    let dir = Path::new(super::INBOX);
    if fingerprint(dir, &name, size)? != stamp {
        return Err(io::ErrorKind::InvalidData.into());
    }
    std::fs::remove_file(dir.join(name))?;
    query(&format!("BEGIN; UPDATE history SET result='deleted' WHERE id={receipt}; DELETE FROM saved_files WHERE receipt={receipt}; COMMIT;")).map(drop)
}

// Old files may have no receipt. Mark only receipts for this exact saved copy.
pub(super) fn mark_deleted(name: &str, size: u64, stamp: &str) -> io::Result<()> {
    query(&format!(
        "BEGIN; UPDATE history SET result='deleted'
         WHERE received=1 AND result='saved' AND name={} AND size={size}
           AND id IN (SELECT receipt FROM saved_files WHERE modified={});
         DELETE FROM saved_files WHERE receipt IN (SELECT id FROM history WHERE result='deleted');
         COMMIT;",
        literal(name),
        literal(stamp)
    ))
    .map(drop)
}

pub(super) fn clear() -> io::Result<()> {
    query("BEGIN; DELETE FROM saved_files; DELETE FROM history; COMMIT;").map(drop)
}
pub(super) const HISTORY_ROWS: usize = 15;
pub(super) fn page(page: usize) -> io::Result<(usize, Vec<Value>)> {
    let skip = page
        .checked_mul(HISTORY_ROWS)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let rows=query(&format!("BEGIN; SELECT count(*) FROM history; SELECT json_object('receipt',coalesce((SELECT receipt FROM saved_files WHERE receipt=history.id),0),'name',name,'size',size,'peer',peer,
        'received',json(CASE received WHEN 1 THEN 'true' ELSE 'false' END),'time',time,'result',result)
        FROM history ORDER BY id DESC LIMIT {HISTORY_ROWS} OFFSET {skip}; COMMIT;"))?;
    let mut lines = rows.lines();
    let count: usize = lines
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or(io::ErrorKind::InvalidData)?;
    let rows = lines
        .map(|line| serde_json::from_str(line).map_err(io::Error::from))
        .collect::<io::Result<Vec<_>>>()?;
    Ok((count.div_ceil(HISTORY_ROWS).max(1), rows))
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert!(overlay_enabled().unwrap());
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
