use mercury_core::database::{DeviceStore, SqliteStore};
use peer_runtime::PeerId;
use std::{collections::BTreeMap, io};

#[derive(Default)]
pub(super) struct Aliases(BTreeMap<String, String>);

impl Aliases {
    pub fn load(db: &SqliteStore) -> io::Result<Self> {
        let mut labels = BTreeMap::new();
        for (peer, prefs) in db.devices()? {
            if prefs.broadcast.is_empty() {
                continue;
            }
            if parse(&peer).is_none() || !valid(&prefs.broadcast) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            labels.insert(peer, prefs.broadcast);
        }
        Ok(Self(labels))
    }

    pub fn forget(&mut self, peer: PeerId) {
        self.0.remove(&format(peer));
    }

    pub fn name(&self, peer: PeerId) -> String {
        let id = format(peer);
        self.0
            .get(&id)
            .cloned()
            .unwrap_or_else(|| id[..12].to_owned())
    }

    // Called only after the authenticated application handshake. A display
    // name never participates in authorization or automatic acceptance.
    pub fn remember_platform(
        &mut self,
        db: &SqliteStore,
        peer: PeerId,
        platform: &str,
    ) -> io::Result<()> {
        let id = format(peer);
        if self.0.contains_key(&id) {
            return Ok(());
        }
        let name = if self.0.values().any(|other| other == platform) {
            format!("{} {}", platform, &id[..6])
        } else {
            platform.to_owned()
        };
        self.update(db, peer, name)
    }

    pub fn update(&mut self, db: &SqliteStore, peer: PeerId, name: String) -> io::Result<()> {
        let id = format(peer);
        if !valid(&name) || (self.0.len() >= 64 && !self.0.contains_key(&id)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        db.write(|tx| {
            tx.execute(
                "INSERT INTO devices(peer,broadcast) VALUES(?1,?2)
            ON CONFLICT(peer) DO UPDATE SET broadcast=excluded.broadcast",
                [&id, &name],
            )
            .map(drop)
        })?;
        self.0.insert(id, name);
        Ok(())
    }
}

pub(super) fn set_name(db: &SqliteStore, name: &str) -> io::Result<()> {
    if !valid(name) || name.len() > peer_runtime::PeerSdk::MAX_DEVICE_NAME_BYTES {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    db.set("device_name", name)
}

pub(super) fn local_name(db: &SqliteStore) -> io::Result<String> {
    if let Some(name) = db.get::<String>("device_name")?
        && valid(&name)
        && name.len() <= 48
    {
        return Ok(name);
    }
    let output = std::process::Command::new("/usr/bin/lipc-get-prop")
        .args(["com.lab126.amazonRegistrationService", "GetDeviceName"])
        .output();
    let mut name = output
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    while name.len() > 48 {
        name.pop();
    }
    if !valid(&name) {
        name = "Kindle Scribe".to_owned();
    }
    Ok(name)
}

fn valid(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 80
        && name.chars().all(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub(super) fn format(peer: PeerId) -> String {
    let mut text = String::with_capacity(64);
    for byte in peer {
        use std::fmt::Write as _;
        write!(text, "{byte:02x}").expect("writing to a String");
    }
    text
}

pub(super) fn parse(text: &str) -> Option<PeerId> {
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut id = [0; 32];
    for (offset, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[offset * 2..][..2], 16).ok()?;
    }
    Some(id)
}

#[test]
fn names_survive_reconnect_and_keep_the_user_alias() {
    let dir = tempfile::tempdir().unwrap();
    let db = SqliteStore::open(dir.path()).unwrap();
    let mut names = Aliases::default();
    names.remember_platform(&db, [1; 32], "Windows").unwrap();
    names.remember_platform(&db, [2; 32], "Windows").unwrap();
    assert_eq!(names.name([1; 32]), "Windows");
    assert_ne!(names.name([2; 32]), "Windows");
    names.update(&db, [1; 32], "书房".into()).unwrap();
    let mut restored = Aliases::load(&db).unwrap();
    restored.remember_platform(&db, [1; 32], "Windows").unwrap();
    assert_eq!(restored.name([1; 32]), "书房");
}
