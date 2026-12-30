use crate::book;
use serde::{
    Deserialize, Serialize,
    de::{Error, MapAccess, Visitor},
};
use serde_json::{Map, Value, json};
use std::fmt;

pub(crate) type Result<T> = std::result::Result<T, &'static str>;
pub(crate) const BAD: &str = "bad_request";
pub(crate) const MAX: u64 = i64::MAX as u64;
pub(crate) const MAX_CONTROL: usize = 32_768;
pub(crate) const MAX_RECEIPT: usize = 512;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub sha256: String,
}

pub fn hex_id() -> String {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).expect("OS random source");
    hex::encode(bytes)
}

pub(crate) fn is_hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(crate) struct Flat;
impl<'de> Visitor<'de> for Flat {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a flat Mercury v3 object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some((key, value)) = a.next_entry::<String, Value>()? {
            if !(value.is_string() || value.is_boolean() || value.is_u64())
                || out.insert(key, value).is_some()
            {
                return Err(A::Error::custom(BAD));
            }
        }
        Ok(Value::Object(out))
    }
}
pub(crate) fn parse(raw: &[u8]) -> Result<Value> {
    if raw.len() > MAX_CONTROL {
        return Err("too_large");
    }
    let mut reader = serde_json::Deserializer::from_slice(raw);
    let obj = serde::Deserializer::deserialize_map(&mut reader, Flat).map_err(|_| BAD)?;
    reader.end().map_err(|_| BAD)?;
    if obj["v"].as_u64().ok_or(BAD)? != 3 {
        return Err("version");
    }
    Ok(obj)
}

pub(crate) fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().ok_or(BAD)
}
fn shape(v: &Value, keys: &[&str]) -> Result<()> {
    let map = v.as_object().ok_or(BAD)?;
    if map.len() != keys.len() || !keys.iter().all(|k| map.contains_key(*k)) {
        Err(BAD)
    } else {
        Ok(())
    }
}
fn platform(v: &Value) -> Result<()> {
    if !matches!(field(v, "platform")?, "android" | "windows" | "kindle")
        || !matches!(field(v, "network")?, "auto" | "lan" | "p2p")
    {
        return Err(BAD);
    }
    Ok(())
}
pub(crate) fn request(v: &Value) -> Result<()> {
    let op = field(v, "op")?;
    if !matches!(op, "idle" | "mercury.hello" | "mercury.invite") && !is_hex(field(v, "id")?, 32) {
        return Err(BAD);
    }
    match op {
        "mercury.forget" => {
            shape(v, &["v", "op", "id", "platform", "network"])?;
            platform(v)?;
            if v["network"] != "auto" {
                return Err(BAD);
            }
        }
        "mercury.forget.commit" => shape(v, &["v", "op", "id"])?,
        "mercury.hello" | "mercury.invite" => {
            platform(v)?;
            if op == "mercury.invite" && v["network"] != "auto" {
                return Err(BAD);
            }
            if v["network"] == "auto" {
                shape(v, &["v", "op", "platform", "network"])?;
            } else {
                shape(v, &["v", "op", "platform", "network", "seen"])?;
                if !is_hex(field(v, "seen")?, 8) {
                    return Err(BAD);
                }
            }
        }
        "idle" => shape(v, &["v", "op"])?,
        "batch.part" => {
            shape(v, &["v", "op", "id", "part", "offset"])?;
            if field(v, "part")?.is_empty() || v["offset"].as_u64().is_none_or(|n| n > MAX) {
                return Err(BAD);
            }
        }
        "batch.offer" => {
            shape(v, &["v", "op", "id", "manifest"])?;
            field(v, "manifest")?;
        }
        "file.offer" | "file.resume" => {
            shape(v, &["v", "op", "id", "name", "kind", "size", "sha256"])?;
            let size = v["size"].as_u64().ok_or(BAD)?;
            if size > MAX {
                return Err("too_large");
            }
            let kind = field(v, "kind")?;
            book::check_offer(
                field(v, "name")?,
                kind,
                size,
                kind != "file" && !kind.starts_with("tree:"),
            )?;
            if !is_hex(field(v, "sha256")?, 64) {
                return Err(BAD);
            }
        }
        "file.pause" => {
            shape(v, &["v", "op", "id", "sender", "paused"])?;
            if !v["sender"].is_boolean() || !v["paused"].is_boolean() {
                return Err(BAD);
            }
        }
        "file.progress" => {
            shape(v, &["v", "op", "id", "bytes"])?;
            if v["bytes"].as_u64().is_none_or(|n| n > MAX) {
                return Err(BAD);
            }
        }
        "file.status" | "file.cancel" | "file.withdraw" => shape(v, &["v", "op", "id"])?,
        _ => return Err(BAD),
    }
    Ok(())
}
const ERRORS: &[&str] = &[
    "bad_request",
    "version",
    "mismatch",
    "busy",
    "rejected",
    "expired",
    "unsafe_name",
    "unsupported_file_type",
    "too_large",
    "no_space",
    "io",
    "hash",
    "length",
    "cancelled",
    "unknown_id",
    "conflict",
];
pub(crate) fn error(v: &Value) -> Result<&'static str> {
    ERRORS.iter().copied().find(|&s| v["error"] == s).ok_or(BAD)
}

fn check_state(v: &Value) -> Result<()> {
    match field(v, "state")? {
        "saved" => {
            shape(v, &["v", "ok", "id", "state", "size", "sha256"])?;
            if !is_hex(field(v, "sha256")?, 64) || !matches!(v["size"].as_u64(), Some(0..=MAX)) {
                return Err(BAD);
            }
        }
        "failed" => {
            shape(v, &["v", "ok", "id", "state", "error"])?;
            error(v)?;
        }
        "cancelled" | "receiving" | "verifying" => shape(v, &["v", "ok", "id", "state"])?,
        _ => return Err(BAD),
    }
    Ok(())
}

// One terminal object, delimited by reverse FIN. Never accept a snapshot
// of a pending transfer as a receipt, even when the byte count matches.
pub(crate) fn receipt(raw: &[u8], offer: &Offer) -> Result<()> {
    if raw.len() > MAX_RECEIPT {
        return Err("too_large");
    }
    let v = parse(raw)?;
    if v["ok"] != true || v["id"] != offer.id {
        return Err("mismatch");
    }
    check_state(&v)?;
    match field(&v, "state")? {
        "saved" if v["size"] == offer.size && v["sha256"] == offer.sha256 => Ok(()),
        "failed" => Err(error(&v)?),
        "cancelled" => Err("cancelled"),
        _ => Err("mismatch"),
    }
}

pub(crate) fn response(raw: &[u8], req: &Value) -> Result<Value> {
    let v = parse(raw)?;
    if req.get("id") != v.get("id") {
        return Err("mismatch");
    }
    if !v["ok"].as_bool().ok_or(BAD)? {
        if req.get("id").is_some() {
            shape(&v, &["v", "id", "ok", "error"])?
        } else {
            shape(&v, &["v", "ok", "error"])?
        }
        return Err(error(&v)?);
    }
    match field(req, "op")? {
        "mercury.forget" => {
            shape(&v, &["v", "ok", "id", "network", "platform"])?;
            platform(&v)?;
            if v["network"] != "auto" {
                return Err(BAD);
            }
        }
        "mercury.forget.commit" => shape(&v, &["v", "ok", "id"])?,
        "mercury.hello" | "mercury.invite" => {
            shape(&v, &["v", "ok", "network", "platform"])?;
            platform(&v)?;
            if req["op"] == "mercury.invite" && v["network"] != "auto" {
                return Err(BAD);
            }
        }
        "file.offer" | "batch.offer" | "batch.part" => shape(&v, &["v", "ok", "id"])?,
        "file.resume" if v["state"] == "ready" => {
            shape(&v, &["v", "ok", "id", "state", "offset", "prefix"])?;
            if !is_hex(field(&v, "prefix")?, 64)
                || !matches!(v["offset"].as_u64(), Some(n) if n <= req["size"].as_u64().ok_or(BAD)?)
            {
                return Err(BAD);
            }
        }
        "file.resume" if v["state"] != "saved" => return Err(BAD),
        "file.resume" | "file.status" | "file.cancel" | "file.withdraw" => check_state(&v)?,
        _ => return Err(BAD),
    }
    Ok(v)
}
pub(crate) fn ok(id: &str) -> Value {
    json!({"v":3,"id":id,"ok":true})
}
pub(crate) fn fail(id: &str, reason: &str) -> Value {
    let mut v = json!({"v":3,"ok":false,"error":reason});
    if is_hex(id, 32) {
        v["id"] = id.into()
    }
    v
}
pub(crate) fn bytes(v: &Value) -> Result<Vec<u8>> {
    let b = serde_json::to_vec(v).map_err(|_| BAD)?;
    if b.len() > MAX_CONTROL {
        Err("too_large")
    } else {
        Ok(b)
    }
}

#[test]
fn reverse_fin_requires_one_matching_terminal_receipt() {
    let offer = Offer {
        id: "11".repeat(16),
        name: "note.txt".into(),
        kind: "file".into(),
        size: 5,
        sha256: "aa".repeat(32),
    };
    let saved =
        json!({"v":3, "ok":true, "state":"saved", "id":offer.id, "size":5, "sha256":offer.sha256});
    let check = |v: &Value| receipt(&bytes(v).unwrap(), &offer);
    assert_eq!(check(&saved), Ok(()));
    for (field, value) in [
        ("id", json!("22".repeat(16))),
        ("size", json!(4)),
        ("sha256", json!("bb".repeat(32))),
        ("extra", json!(true)),
        ("ok", json!(false)),
        ("v", json!(2)),
    ] {
        let mut wrong = saved.clone();
        wrong[field] = value;
        assert!(check(&wrong).is_err(), "{wrong}");
    }
    for state in ["receiving", "verifying"] {
        assert_eq!(
            check(&json!({"v":3,"ok":true,"state":state,"id":offer.id})),
            Err("mismatch")
        );
    }
    assert_eq!(
        check(&json!({"v":3,"ok":true,"state":"failed","error":"hash","id":offer.id})),
        Err("hash")
    );
    assert_eq!(
        check(&json!({"v":3,"ok":true,"state":"cancelled","id":offer.id})),
        Err("cancelled")
    );
    assert_eq!(receipt(&[], &offer), Err(BAD));
    assert_eq!(
        receipt(format!("{saved}{saved}").as_bytes(), &offer),
        Err(BAD)
    );
    assert_eq!(receipt(&[b' '; MAX_RECEIPT + 1], &offer), Err("too_large"));
}

#[test]
fn resume_requires_a_bounded_offset_and_sha256_prefix() {
    let id = "a1".repeat(16);
    let req = json!({"v":3,"op":"file.resume","id":id,"name":"a","kind":"file",
        "size":10,"sha256":"aa".repeat(32)});
    request(&req).unwrap();
    let ready =
        json!({"v":3,"ok":true,"id":id,"state":"ready","offset":10,"prefix":"ab".repeat(32)});
    let check = |v: &Value| response(&bytes(v).unwrap(), &req);
    assert_eq!(check(&ready), Ok(ready.clone()));
    for (field, value) in [
        ("offset", json!(11)),
        ("offset", json!(-1)),
        ("prefix", json!("ab".repeat(20))),
        ("prefix", json!("zz".repeat(32))),
        ("state", json!("receiving")),
        ("extra", json!(true)),
    ] {
        let mut invalid = ready.clone();
        invalid[field] = value;
        assert_eq!(check(&invalid), Err(BAD));
    }
    assert_eq!(check(&ok(&id)), Err(BAD));
}

#[test]
fn protocol_messages() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/messages.json")).unwrap();
    for case in cases {
        let parsed = parse(case["json"].as_str().unwrap().as_bytes()).and_then(|v| request(&v));
        assert_eq!(parsed.is_ok(), case["valid"], "{case}");
    }
    assert!(parse(&[0xff]).is_err());
    assert!(parse(&[b' '; 32769]).is_err());
}

#[test]
fn control_bounds_and_auto_only_operations() {
    let id = "01".repeat(16);
    assert_eq!(
        request(&json!({"v":3,"op":"batch.part","id":id,"offset":MAX+1,"part":"x"})),
        Err(BAD)
    );
    for network in ["auto", "lan"] {
        assert_eq!(
            request(
                &json!({"v":3,"op":"mercury.invite","network":network,"platform":"android","seen":"01234567"})
            ),
            Err(BAD)
        );
    }
    let req = json!({"op":"mercury.forget","id":id});
    let reply = json!({"v":3,"ok":true,"id":id,"network":"lan","platform":"android"});
    assert_eq!(response(&bytes(&reply).unwrap(), &req), Err(BAD));
}
