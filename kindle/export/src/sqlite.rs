use crate::{err, Result};
use std::collections::HashSet;

#[derive(Debug, Clone)]
pub enum Cell {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
}
impl Cell {
    pub fn text(&self) -> Result<&str> {
        match self {
            Self::Text(s) => Ok(s),
            _ => Err(err("SQLITE_CELL_TYPE")),
        }
    }
    pub fn int(&self) -> Result<i64> {
        match self {
            Self::Int(n) => Ok(*n),
            _ => Err(err("SQLITE_CELL_TYPE")),
        }
    }
    pub fn blob(&self) -> Result<&[u8]> {
        match self {
            Self::Blob(s) => Ok(s),
            _ => Err(err("SQLITE_CELL_TYPE")),
        }
    }
}
fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    if n > data.len() {
        return Err(err("SQLITE_TRUNCATED"));
    }
    let (a, b) = data.split_at(n);
    *data = b;
    Ok(a)
}
fn var(data: &mut &[u8]) -> Result<u64> {
    let mut n = 0;
    for i in 0..9 {
        let b = take(data, 1)?[0];
        if i == 8 {
            return Ok((n << 8) | b as u64);
        }
        n = (n << 7) | (b & 127) as u64;
        if b & 128 == 0 {
            return Ok(n);
        }
    }
    unreachable!()
}
fn be16(x: &[u8]) -> usize {
    u16::from_be_bytes(x.try_into().unwrap()) as usize
}
fn be32(x: &[u8]) -> usize {
    u32::from_be_bytes(x.try_into().unwrap()) as usize
}
fn row(data: &[u8]) -> Result<Vec<Cell>> {
    let mut header = data;
    let len = usize::try_from(var(&mut header)?).map_err(|_| err("SQLITE_RECORD_SIZE"))?;
    if len > data.len() || len < data.len() - header.len() {
        return Err(err("SQLITE_RECORD"));
    }
    let mut payload = &data[len..];
    header = &header[..len - (data.len() - header.len())];
    let mut cells = Vec::new();
    while !header.is_empty() {
        let t = var(&mut header)?;
        let cell = match t {
            0 => Cell::Null,
            1..=6 => {
                let n = [0, 1, 2, 3, 4, 6, 8][t as usize];
                let b = take(&mut payload, n)?;
                let mut v = if b[0] & 128 != 0 { -1i64 } else { 0 };
                for x in b {
                    v = (v << 8) | *x as i64;
                }
                Cell::Int(v)
            }
            8 | 9 => Cell::Int(t as i64 - 8),
            12.. => {
                let b = take(
                    &mut payload,
                    usize::try_from((t - 12) / 2).map_err(|_| err("SQLITE_RECORD_SIZE"))?,
                )?;
                if t % 2 == 0 {
                    Cell::Blob(b.to_vec())
                } else {
                    Cell::Text(String::from_utf8(b.to_vec()).map_err(|_| err("SQLITE_ENCODING"))?)
                }
            }
            _ => return Err(err("SQLITE_SERIAL_TYPE")),
        };
        cells.push(cell);
    }
    if !payload.is_empty() {
        return Err(err("SQLITE_RECORD_TRAILING"));
    }
    Ok(cells)
}

pub struct Database {
    data: Vec<u8>,
    page: usize,
    usable: usize,
}
impl Database {
    pub fn open(mut data: Vec<u8>) -> Result<Self> {
        if !data.starts_with(b"SQLite format 3\0") || data.len() < 100 {
            return Err(err("NOT_SQLITE_KDF"));
        }
        if data.get(1024..1028) == Some(&[0xfa, 0x50, 0x0a, 0x5f]) {
            // The KDF record framing inserts a fixed-size metadata record after
            // each 1 MiB data interval. No encrypted payloads are decoded.
            let mut read = 1024;
            let mut write = 1024;
            while read < data.len() {
                if data.get(read..read + 4) != Some(&[0xfa, 0x50, 0x0a, 0x5f])
                    || read + 1024 > data.len()
                {
                    return Err(err("KDF_FINGERPRINT_LAYOUT"));
                }
                read += 1024;
                let end = (read + 1024 * 1024).min(data.len());
                let length = end - read;
                data.copy_within(read..end, write);
                write += length;
                read = end;
            }
            data.truncate(write);
        }
        let raw = be16(&data[16..18]);
        let page = if raw == 1 { 65536 } else { raw };
        if page < 512
            || !page.is_power_of_two()
            || !data.len().is_multiple_of(page)
            || be32(&data[56..60]) != 1
        {
            return Err(err("SQLITE_LAYOUT"));
        }
        let usable = page - data[20] as usize;
        if usable < 480 || be32(&data[28..32]) > data.len() / page {
            return Err(err("SQLITE_LAYOUT"));
        }
        Ok(Self { data, page, usable })
    }
    fn page(&self, n: usize) -> Result<&[u8]> {
        if n == 0 || n > self.data.len() / self.page {
            return Err(err("SQLITE_PAGE_NUMBER"));
        }
        Ok(&self.data[(n - 1) * self.page..(n - 1) * self.page + self.usable])
    }
    pub fn table(&self, name: &str) -> Result<Option<Vec<Vec<Cell>>>> {
        // An overflow page belongs to exactly one cell. Count b-tree and overflow
        // pages together across the schema and table, bounded by the database size.
        let mut seen = HashSet::new();
        let schema = self.rows(1, &mut seen)?;
        for r in schema {
            if r.len() == 5 && r[0].text()? == "table" && r[1].text()? == name {
                return self
                    .rows(
                        usize::try_from(r[3].int()?).map_err(|_| err("SQLITE_RECORD_SIZE"))?,
                        &mut seen,
                    )
                    .map(Some);
            }
        }
        Ok(None)
    }
    fn rows(&self, n: usize, seen: &mut HashSet<usize>) -> Result<Vec<Vec<Cell>>> {
        let mut rows = Vec::new();
        self.walk(n, seen, &mut rows, 0)?;
        Ok(rows)
    }
    fn walk(
        &self,
        n: usize,
        seen: &mut HashSet<usize>,
        rows: &mut Vec<Vec<Cell>>,
        depth: usize,
    ) -> Result<()> {
        if depth > 64 || !seen.insert(n) {
            return Err(err("SQLITE_BTREE_CYCLE"));
        }
        let page = self.page(n)?;
        let offset = if n == 1 { 100 } else { 0 };
        let h = page
            .get(offset..offset + 8)
            .ok_or_else(|| err("SQLITE_BTREE"))?;
        let index = h[0] == 10 || h[0] == 2;
        let leaf = h[0] == 13 || h[0] == 10;
        let interior = h[0] == 5 || h[0] == 2;
        if !leaf && !interior {
            return Err(err("SQLITE_UNSUPPORTED_BTREE"));
        }
        let count = be16(&h[3..5]);
        let start = offset + if leaf { 8 } else { 12 };
        let ptrs = page
            .get(start..start + count * 2)
            .ok_or_else(|| err("SQLITE_BTREE"))?;
        for p in ptrs.as_chunks::<2>().0 {
            let mut cell = page.get(be16(p)..).ok_or_else(|| err("SQLITE_BTREE"))?;
            if interior {
                let child = be32(take(&mut cell, 4)?);
                self.walk(child, seen, rows, depth + 1)?;
                if !index {
                    continue;
                }
            }
            let len = usize::try_from(var(&mut cell)?).map_err(|_| err("SQLITE_RECORD_SIZE"))?;
            if len > self.data.len() {
                return Err(err("SQLITE_RECORD_SIZE"));
            }
            if !index {
                let _rowid = var(&mut cell)?;
            }
            let x = if index {
                (self.usable - 12) * 64 / 255 - 23
            } else {
                self.usable - 35
            };
            let m = (self.usable - 12) * 32 / 255 - 23;
            let local = if len <= x {
                len
            } else {
                let k = m + (len - m) % (self.usable - 4);
                if k <= x {
                    k
                } else {
                    m
                }
            };
            let inline = take(&mut cell, local)?;
            if local == len {
                rows.push(row(inline)?);
                continue;
            }
            let mut payload = inline.to_vec();
            if local < len {
                let mut next = be32(take(&mut cell, 4)?);
                while payload.len() < len {
                    if !seen.insert(next) {
                        return Err(err("SQLITE_OVERFLOW_CYCLE"));
                    }
                    let p = self.page(next)?;
                    next = be32(&p[..4]);
                    let size = (len - payload.len()).min(p.len() - 4);
                    payload.extend_from_slice(&p[4..4 + size]);
                }
                if next != 0 {
                    return Err(err("SQLITE_OVERFLOW_LENGTH"));
                }
            }
            rows.push(row(&payload)?);
        }
        if interior {
            self.walk(be32(&page[offset + 8..offset + 12]), seen, rows, depth + 1)?
        }
        Ok(())
    }
}
