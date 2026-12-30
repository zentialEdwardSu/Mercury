//! Mercury file policy. General transfers preserve arbitrary file bytes.
use crate::{
    Offer,
    wire::{MAX, Result, hex_id},
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};
use unicode_normalization_alignments::UnicodeNormalization;

pub const UNSUPPORTED: &str = "unsupported_file_type";
pub(crate) const NAME_LIMIT: usize = 180;
const UNSAFE: &str = "unsafe_name";
pub(crate) const CHUNK: usize = 65536;

pub fn invisible(c: char) -> bool {
    c.is_control()
        || (c != ' ' && c.is_whitespace())
        || matches!(c,
        '\u{ad}'|'\u{600}'..='\u{605}'|'\u{61c}'|'\u{6dd}'|'\u{70f}'|'\u{890}'|'\u{891}'|'\u{8e2}'|
        '\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{2215}'|'\u{2044}'|'\u{feff}'|
        '\u{fff9}'..='\u{fffb}'|'\u{110bd}'|'\u{110cd}'|'\u{13430}'..='\u{1343f}'|'\u{1bca0}'..='\u{1bca3}'|
        '\u{1d173}'..='\u{1d17a}'|'\u{e0001}'|'\u{e0020}'..='\u{e007f}')
}
fn safe(name: &str, kindle: bool) -> Result<()> {
    let unsafe_char = |c: char| invisible(c) || "\\/:*?\"<>|".contains(c);
    if name.is_empty()
        || name.len() > NAME_LIMIT
        || name.trim() != name
        || name.starts_with('.')
        || name.ends_with('.')
        || name.chars().any(unsafe_char)
    {
        return Err(UNSAFE);
    }
    let base = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_lowercase();
    if matches!(
        base.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) || ["com", "lpt"].iter().any(|p| {
        base.strip_prefix(p)
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    }) {
        return Err(UNSAFE);
    }
    if !kindle {
        return Ok(());
    }
    for part in name.rsplit_once('.').map_or("", |p| p.0).split('.').skip(1) {
        if matches!(
            part.trim().to_ascii_lowercase().as_str(),
            "sh" | "exe"
                | "bat"
                | "cmd"
                | "ps1"
                | "apk"
                | "bin"
                | "txt"
                | "kfx"
                | "zip"
                | "js"
                | "vbs"
                | "com"
                | "scr"
                | "msi"
                | "lnk"
                | "jar"
                | "html"
                | "htm"
                | "kpkg"
                | "pdf"
                | "epub"
                | "mobi"
                | "azw3"
        ) {
            return Err(UNSUPPORTED);
        }
    }
    Ok(())
}

pub const KINDLE_LIMIT: u64 = 1 << 30;

pub(crate) fn safe_name(name: &str, kindle: bool) -> Result<()> {
    safe(name, kindle)?;
    safe(&name.nfc().map(|c| c.0).collect::<String>(), kindle)?;
    safe(&name.nfkc().map(|c| c.0).collect::<String>(), kindle)
}

pub fn kind(name: &str) -> Result<&'static str> {
    safe_name(name, true)?;
    let ext = name.rsplit_once('.').ok_or(UNSUPPORTED)?.1;
    [
        "pdf", "txt", "mobi", "prc", "azw", "azw1", "azw3", "kfx", "azw8", "azw4", "tpz", "pobi",
        "kdf", "yj",
    ]
    .into_iter()
    .find(|k| k.eq_ignore_ascii_case(ext))
    .ok_or(UNSUPPORTED)
}

pub(crate) fn check_offer(name: &str, k: &str, size: u64, kindle: bool) -> Result<()> {
    if size > if kindle { KINDLE_LIMIT } else { MAX } {
        return Err("too_large");
    }
    if !kindle && let Some(tree) = k.strip_prefix("tree:") {
        if !crate::wire::is_hex(tree, 32)
            || name.len() > 2048
            || !name.contains('/')
            || (name.ends_with('/') && size != 0)
        {
            return Err(UNSAFE);
        }
        let components = name.strip_suffix('/').unwrap_or(name).split('/');
        for (i, component) in components.enumerate() {
            if i >= 32 || canonical(component, false)? != component {
                return Err(UNSAFE);
            }
        }
        return Ok(());
    }
    if kindle {
        check(size > 0 && kind(name)? == k)
    } else {
        safe_name(name, false)?;
        check(k == "file")
    }
}

/// Normalize a display name and validate it against the selected route.
pub fn canonical(name: &str, kindle: bool) -> Result<String> {
    let mut out = name.nfc().map(|c| c.0).collect::<String>();
    if kindle {
        let k = kind(&out)?;
        out.truncate(out.len() - k.len());
        out.push_str(k);
    } else {
        safe_name(&out, false)?;
    }
    Ok(out)
}
fn check(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(UNSUPPORTED)
}
fn read(file: &mut File, offset: u64, len: usize) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset)).map_err(|_| "io")?;
    let mut buf = vec![0; len];
    for part in buf.chunks_mut(CHUNK) {
        file.read_exact(part).map_err(|_| UNSUPPORTED)?
    }
    Ok(buf)
}
pub(crate) fn header(k: &str, b: &[u8]) -> Result<()> {
    check(match k {
        "pdf" => matches!(
            b,
            [
                b'%',
                b'P',
                b'D',
                b'F',
                b'-',
                b'1',
                b'.',
                b'0'..=b'7',
                b'\r' | b'\n',
                ..
            ] | [
                b'%',
                b'P',
                b'D',
                b'F',
                b'-',
                b'2',
                b'.',
                b'0',
                b'\r' | b'\n',
                ..
            ]
        ),
        "file" => true,
        "txt" => !b.contains(&0) || b.starts_with(&[0xff, 0xfe]) || b.starts_with(&[0xfe, 0xff]),
        "kfx" | "yj" => b.starts_with(b"CONT"),
        "kdf" => b.starts_with(b"SQLite format 3\0"),
        "tpz" | "azw1" => b.starts_with(b"TPZ0"),
        "mobi" | "prc" | "azw" | "azw3" | "azw4" | "azw8" | "pobi" => {
            b.get(60..68) == Some(b"BOOKMOBI")
        }
        _ => false,
    })
}
fn pdf(f: &mut File, n: u64) -> Result<()> {
    let start = n.saturating_sub(4096);
    let buf = read(f, start, (n - start) as usize)?;
    let mut lines = buf
        .rsplit(|c| matches!(c, b'\n' | b'\r'))
        .map(|l| l.trim_ascii_end())
        .filter(|l| !l.is_empty());
    check(lines.next() == Some(&b"%%EOF"[..]))?;
    let digits = lines.next().ok_or(UNSUPPORTED)?.trim_ascii_start();
    check(digits.iter().all(u8::is_ascii_digit) && lines.next() == Some(&b"startxref"[..]))?;
    let off = std::str::from_utf8(digits)
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or(UNSUPPORTED)?;
    check(off < n)
}
fn be(b: &[u8], i: usize) -> usize {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize
}
fn short(b: &[u8], i: usize) -> usize {
    u16::from_be_bytes([b[i], b[i + 1]]) as usize
}
fn read_eight(f: &mut File, offset: usize) -> Result<[u8; 8]> {
    let mut buf = [0; 8];
    f.seek(SeekFrom::Start(offset as u64)).map_err(|_| "io")?;
    f.read_exact(&mut buf).map_err(|_| UNSUPPORTED)?;
    Ok(buf)
}
fn palm(f: &mut File, n: u64, k: &str) -> Result<()> {
    let count = short(&read(f, 76, 2)?, 0);
    check(count >= 2 && be(&read(f, 72, 4)?, 0) == 0)?;
    let table = read(f, 78, count * 8)?;
    let mut last = 77 + count * 8;
    for record in table.as_chunks::<8>().0 {
        let pos = be(record, 0);
        check(pos > last && pos < n as usize)?;
        last = pos;
    }
    let start = be(&table, 0);
    let end = be(&table, 8);
    check(end.saturating_sub(start) >= 132)?;
    let head = read(f, start as u64, 132)?;
    let length = be(&head, 20);
    check(
        matches!(short(&head, 0), 1 | 2 | 17480)
            && be(&head, 4) > 0
            && (1..count).contains(&short(&head, 8))
            && be(&head, 4) <= short(&head, 8) * short(&head, 10)
            && short(&head, 12) == 0
            && &head[16..20] == b"MOBI"
            && length >= 116
            && length <= end.saturating_sub(start + 16)
            && match k {
                "mobi" => be(&head, 36) == 6,
                "azw3" => be(&head, 36) == 8,
                _ => matches!(be(&head, 36), 6 | 8),
            },
    )?;
    if length >= 164 {
        check(read_eight(f, start + 172)? == [0; 8])?;
    }
    if be(&head, 128) & 0x40 != 0 {
        let at = start + 16 + length;
        let ex = read(f, at as u64, 12)?;
        let len = be(&ex, 4);
        let fields = be(&ex, 8);
        check(ex.starts_with(b"EXTH") && (12..=end - at).contains(&len) && fields <= 4096)?;
        let mut pos = 12;
        for _ in 0..fields {
            check(len - pos >= 8)?;
            let field = read_eight(f, at + pos)?;
            let size = be(&field, 4);
            check(be(&field, 0) != 121 && (8..=len - pos).contains(&size))?;
            pos += size;
        }
    }
    // Hybrid KF8 files have a dedicated eight-byte boundary record.
    for i in 1..count {
        let pos = be(&table, i * 8);
        let next = if i + 1 == count {
            n as usize
        } else {
            be(&table, i * 8 + 8)
        };
        if next - pos == 8 {
            check(&read_eight(f, pos)? != b"BOUNDARY")?;
        }
    }
    Ok(())
}

pub fn validate(name: &str, file: &mut File) -> Result<Offer> {
    validate_for(name, file, true)
}
/// A checked Kindle file, held open from preflight through transmission.
/// Keep the offer private so callers cannot supply unchecked metadata or hashes.
pub struct PreparedKindle {
    file: File,
    offer: Offer,
    modified: std::time::SystemTime,
}

impl PreparedKindle {
    pub fn new(name: &str, mut file: File, cancelled: impl Fn() -> bool) -> Result<Self> {
        let modified = file
            .metadata()
            .and_then(|m| m.modified())
            .map_err(|_| "io")?;
        let offer = validate_cancellable(name, &mut file, true, cancelled)?;
        Ok(Self {
            file,
            offer,
            modified,
        })
    }

    pub fn size(&self) -> u64 {
        self.offer.size
    }

    pub(crate) fn into_parts(mut self) -> Result<(File, Offer)> {
        let metadata = self.file.metadata().map_err(|_| "io")?;
        if metadata.len() != self.offer.size
            || metadata.modified().map_err(|_| "io")? != self.modified
        {
            return Err("length");
        }
        self.file.rewind().map_err(|_| "io")?;
        Ok((self.file, self.offer))
    }
}

pub fn validate_for(name: &str, file: &mut File, kindle: bool) -> Result<Offer> {
    validate_cancellable(name, file, kindle, || false)
}

pub(crate) fn validate_cancellable(
    name: &str,
    file: &mut File,
    kindle: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Offer> {
    let k = if kindle { kind(name)? } else { "file" };
    let meta = file.metadata().map_err(|_| "io")?;
    let size = meta.len();
    check_offer(name, k, size, kindle)?;
    check(meta.is_file())?;
    if kindle {
        header(k, &read(file, 0, size.min(78) as usize)?)?;
        match k {
            "pdf" => pdf(file, size)?,
            "mobi" | "azw3" | "prc" | "azw" | "azw4" | "azw8" | "pobi" => palm(file, size, k)?,
            _ => {}
        }
    }
    file.rewind().map_err(|_| "io")?;
    let mut digest = Sha256::new();
    let mut buf = vec![0; CHUNK];
    let mut count = 0;
    loop {
        if cancelled() {
            return Err("cancelled");
        }
        let n = file.read(&mut buf).map_err(|_| "io")?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > size {
            return Err("length");
        }
        digest.update(&buf[..n]);
    }
    if count != size {
        return Err("length");
    }
    file.rewind().map_err(|_| "io")?;
    Ok(Offer {
        id: hex_id(),
        name: name.into(),
        size,
        sha256: hex::encode(digest.finalize()),
        kind: k.into(),
    })
}

#[test]
fn prepared_kindle_checks_once_and_rejects_changed_or_cancelled_files() {
    use std::io::{Seek, Write};
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"%PDF-1.7\nxref\nstartxref\n9\n%%EOF\n")
        .unwrap();
    let expected = validate("export.pdf", &mut file).unwrap();
    let prepare = |stop| PreparedKindle::new("export.pdf", file.try_clone().unwrap(), move || stop);
    assert!(matches!(prepare(true), Err("cancelled")));
    let (mut reader, offer) = prepare(false).unwrap().into_parts().unwrap();
    assert_eq!(offer.sha256, expected.sha256);
    assert_eq!(reader.stream_position().unwrap(), 0);
    let pending = prepare(false).unwrap();
    file.set_len(1).unwrap();
    assert!(matches!(pending.into_parts(), Err("length")));
    assert!(prepare(false).is_err());
}

#[test]
fn route_policy() {
    assert_eq!(check_offer("raw", "file", 0, false), Ok(()));
    assert_eq!(check_offer("movie.mov", "file", 1 << 34, false), Ok(()));
    assert_eq!(check_offer("a.txt", "txt", KINDLE_LIMIT, true), Ok(()));
    assert_eq!(
        check_offer("a.txt", "txt", KINDLE_LIMIT + 1, true),
        Err("too_large")
    );
    for n in ["a.epub", "a.txt", "x.kfx", "a.sh.pdf"] {
        assert!(check_offer(n, "file", 1, true).is_err());
    }
    assert_eq!(check_offer("a.txt", "txt", 0, true), Err(UNSUPPORTED));
    assert!(check_offer("../file", "file", 2, false).is_err());
    assert!(check_offer("CON.txt", "file", 1, false).is_err());
    assert_eq!(kind("a.PRC"), Ok("prc"));
}

#[test]
fn tree_policy_rejects_absolute_noncanonical_and_reserved_components() {
    let tree = format!("tree:{}", "a".repeat(32));
    assert!(check_offer("Trip/data.txt", &tree, 3, false).is_ok());
    assert!(check_offer("Trip/empty/", &tree, 0, false).is_ok());
    assert!(check_offer("Trip/empty/", &tree, 1, false).is_err());
    assert!(check_offer("Trip/data.txt", &tree, 3, true).is_err());
    for name in [
        "/root/file",
        "../root",
        "root/../file",
        "root/./file",
        "root/CON.txt",
        "root//file",
        "C:/file",
        "root/dir\\file",
        "root/.hidden",
        "root/foo:stream",
    ] {
        assert!(check_offer(name, &tree, 0, false).is_err(), "{name}");
    }
}
