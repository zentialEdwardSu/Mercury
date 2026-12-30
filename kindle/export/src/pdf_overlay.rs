use crate::{err, Result};
mod subset;
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Seek, Write},
};

#[derive(Clone, Debug)]
enum Value {
    Scalar(Vec<u8>),
    Array(Vec<Value>),
    Dict(BTreeMap<Vec<u8>, Value>),
    Ref(u32, u16),
}

impl Value {
    fn dict(&self) -> Result<&BTreeMap<Vec<u8>, Value>> {
        match self {
            Self::Dict(d) => Ok(d),
            _ => Err(err("PDF_EXPECTED_DICTIONARY")),
        }
    }
    fn arr(&self) -> Result<&[Value]> {
        match self {
            Self::Array(a) => Ok(a),
            _ => Err(err("PDF_EXPECTED_ARRAY")),
        }
    }
    fn bytes(&self) -> Result<&[u8]> {
        match self {
            Self::Scalar(s) => Ok(s),
            _ => Err(err("PDF_EXPECTED_SCALAR")),
        }
    }
    fn uint(&self) -> Result<u64> {
        std::str::from_utf8(self.bytes()?)?
            .parse()
            .map_err(|_| err("PDF_INTEGER"))
    }
    fn number(&self) -> Result<f64> {
        let n: f64 = std::str::from_utf8(self.bytes()?)?
            .parse()
            .map_err(|_| err("PDF_NUMBER"))?;
        if !n.is_finite() {
            return Err(err("PDF_NUMBER"));
        }
        Ok(n)
    }
    fn reference(&self) -> Result<(u32, u16)> {
        match self {
            Self::Ref(id, generation) => Ok((*id, *generation)),
            _ => Err(err("PDF_EXPECTED_REFERENCE")),
        }
    }
    fn write(&self, output: &mut Vec<u8>) -> Result<()> {
        match self {
            Self::Scalar(s) => output.extend_from_slice(s),
            Self::Ref(id, generation) => write!(output, "{id} {generation} R")?,
            Self::Array(items) => {
                output.extend_from_slice(b"[");
                for v in items {
                    v.write(output)?;
                    output.push(b' ');
                }
                output.push(b']');
            }
            Self::Dict(fields) => {
                output.extend_from_slice(b"<<");
                for (k, v) in fields {
                    output.push(b' ');
                    output.extend_from_slice(k);
                    output.push(b' ');
                    v.write(output)?;
                }
                output.extend_from_slice(b" >>");
            }
        }
        Ok(())
    }
}

struct Parser<'a> {
    data: &'a [u8],
    pos: usize,
}
fn space(b: u8) -> bool {
    [0, 9, 10, 12, 13, 32].contains(&b)
}
fn delim(b: u8) -> bool {
    space(b) || b"()<>[]{}/%".contains(&b)
}

impl<'a> Parser<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn skip(&mut self) {
        loop {
            while self.data.get(self.pos).is_some_and(|b| space(*b)) {
                self.pos += 1;
            }
            if self.data.get(self.pos) != Some(&b'%') {
                break;
            }
            while self
                .data
                .get(self.pos)
                .is_some_and(|b| *b != b'\n' && *b != b'\r')
            {
                self.pos += 1;
            }
        }
    }
    fn starts(&self, prefix: &[u8]) -> bool {
        self.data
            .get(self.pos..)
            .is_some_and(|s| s.starts_with(prefix))
    }
    fn next(&mut self) -> Result<&'a [u8]> {
        self.skip();
        let start = self.pos;
        while self.data.get(self.pos).is_some_and(|b| !delim(*b)) {
            self.pos += 1
        }
        if self.pos == start {
            return Err(err("PDF_TOKEN"));
        }
        Ok(&self.data[start..self.pos])
    }
    fn integer(&mut self) -> Result<u64> {
        std::str::from_utf8(self.next()?)?
            .parse()
            .map_err(|_| err("PDF_INTEGER"))
    }
    fn keyword(&mut self, key: &[u8]) -> Result<()> {
        if self.next()? != key {
            return Err(err("PDF_KEYWORD"));
        }
        Ok(())
    }
    fn value(&mut self, depth: usize) -> Result<Value> {
        self.skip();
        if depth > 128 {
            return Err(err("PDF_DEPTH"));
        }
        let start = self.pos;
        let b = *self.data.get(start).ok_or_else(|| err("PDF_TRUNCATED"))?;
        if self.starts(b"<<") {
            self.pos += 2;
            let mut map = BTreeMap::new();
            loop {
                self.skip();
                if self.starts(b">>") {
                    self.pos += 2;
                    break;
                }
                let key = self.name()?;
                if map.insert(key, self.value(depth + 1)?).is_some() {
                    return Err(err("PDF_DUPLICATE_KEY"));
                }
            }
            return Ok(Value::Dict(map));
        }
        if b == b'[' {
            self.pos += 1;
            let mut values = Vec::new();
            loop {
                self.skip();
                if self.starts(b"]") {
                    self.pos += 1;
                    break;
                }
                values.push(self.value(depth + 1)?);
            }
            return Ok(Value::Array(values));
        }
        if b == b'/' {
            return self.name().map(Value::Scalar);
        }
        if b == b'<' {
            self.pos += 1;
            while !self.starts(b">") {
                if self.pos >= self.data.len() {
                    return Err(err("PDF_HEX_STRING"));
                }
                self.pos += 1;
            }
            self.pos += 1;
            return Ok(Value::Scalar(self.data[start..self.pos].to_vec()));
        }
        if b == b'(' {
            self.pos += 1;
            let mut nesting = 1usize;
            while nesting != 0 {
                let x = *self.data.get(self.pos).ok_or_else(|| err("PDF_STRING"))?;
                self.pos += 1;
                match x {
                    b'(' => nesting += 1,
                    b')' => nesting -= 1,
                    b'\\' => {
                        self.pos += 1;
                        if self.pos > self.data.len() {
                            return Err(err("PDF_STRING"));
                        }
                    }
                    _ => {}
                }
            }
            return Ok(Value::Scalar(self.data[start..self.pos].to_vec()));
        }
        let first = self.next()?.to_vec();
        let saved = self.pos;
        if let Ok(id) = std::str::from_utf8(&first).unwrap_or("").parse::<u32>() {
            if let Ok(generation) = self.integer() {
                if let Ok(generation) = u16::try_from(generation) {
                    if self.keyword(b"R").is_ok() {
                        return Ok(Value::Ref(id, generation));
                    }
                }
            }
            self.pos = saved;
        }
        Ok(Value::Scalar(first))
    }
    fn name(&mut self) -> Result<Vec<u8>> {
        self.skip();
        let start = self.pos;
        if !self.starts(b"/") {
            return Err(err("PDF_NAME"));
        }
        self.pos += 1;
        while self.data.get(self.pos).is_some_and(|b| !delim(*b)) {
            self.pos += 1
        }
        // Escaped names can shadow dictionary keys. Refuse, rather than risk missing /Encrypt.
        let name = &self.data[start..self.pos];
        if name.contains(&b'#') {
            return Err(err("PDF_ESCAPED_NAME_UNSUPPORTED"));
        }
        Ok(name.to_vec())
    }
    fn indirect(&mut self) -> Result<(u32, u16, Value)> {
        let id = u32::try_from(self.integer()?).map_err(|_| err("PDF_OBJECT_ID"))?;
        let gen = u16::try_from(self.integer()?).map_err(|_| err("PDF_OBJECT_ID"))?;
        self.keyword(b"obj")?;
        Ok((id, gen, self.value(0)?))
    }
    fn stream(&mut self, length: usize) -> Result<&'a [u8]> {
        self.keyword(b"stream")?;
        if self.starts(b"\r\n") {
            self.pos += 2
        } else if self.starts(b"\n") || self.starts(b"\r") {
            self.pos += 1
        } else {
            return Err(err("PDF_STREAM_EOL"));
        }
        let end = self
            .pos
            .checked_add(length)
            .ok_or_else(|| err("PDF_STREAM_RANGE"))?;
        let bytes = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| err("PDF_STREAM_RANGE"))?;
        self.pos = end;
        self.keyword(b"endstream")?;
        Ok(bytes)
    }
}

fn get<'a>(dict: &'a BTreeMap<Vec<u8>, Value>, key: &[u8]) -> Result<&'a Value> {
    dict.get(key).ok_or_else(|| err("PDF_MISSING_FIELD"))
}
fn inflate(data: &[u8], dict: &BTreeMap<Vec<u8>, Value>) -> Result<Vec<u8>> {
    let filter = dict.get(b"/Filter".as_slice());
    let mut output = Vec::new();
    match filter {
        None => output.extend_from_slice(data),
        Some(Value::Scalar(name)) if name == b"/FlateDecode" => {
            ZlibDecoder::new(data)
                .take(64 * 1024 * 1024 + 1)
                .read_to_end(&mut output)?;
            if output.len() > 64 * 1024 * 1024 {
                return Err(err("PDF_STREAM_LIMIT"));
            }
        }
        _ => return Err(err("PDF_FILTER_UNSUPPORTED")),
    }
    let Some(params) = dict.get(b"/DecodeParms".as_slice()) else {
        return Ok(output);
    };
    let params = params.dict()?;
    let predictor = params
        .get(b"/Predictor".as_slice())
        .map(Value::uint)
        .transpose()?
        .unwrap_or(1);
    if predictor == 1 {
        return Ok(output);
    }
    if !(10..=15).contains(&predictor) {
        return Err(err("PDF_PREDICTOR_UNSUPPORTED"));
    }
    let columns =
        usize::try_from(get(params, b"/Columns")?.uint()?).map_err(|_| err("PDF_PREDICTOR"))?;
    let colors = params
        .get(b"/Colors".as_slice())
        .map(Value::uint)
        .transpose()?
        .unwrap_or(1);
    let bits = params
        .get(b"/BitsPerComponent".as_slice())
        .map(Value::uint)
        .transpose()?
        .unwrap_or(8);
    if columns == 0
        || columns > 1024
        || colors != 1
        || bits != 8
        || output.len() % (columns + 1) != 0
    {
        return Err(err("PDF_PREDICTOR"));
    }
    let mut previous = vec![0u8; columns];
    let mut decoded = Vec::new();
    for row in output.chunks_exact(columns + 1) {
        let filter = row[0];
        let mut next = Vec::with_capacity(columns);
        for (i, x) in row[1..].iter().enumerate() {
            let left = if i > 0 { next[i - 1] } else { 0 };
            let above = previous[i];
            let upper_left = if i > 0 { previous[i - 1] } else { 0 };
            let d = match filter {
                0 => 0,
                1 => left,
                2 => above,
                3 => ((left as u16 + above as u16) / 2) as u8,
                4 => {
                    let p = left as i32 + above as i32 - upper_left as i32;
                    let a = (p - left as i32).abs();
                    let b = (p - above as i32).abs();
                    let c = (p - upper_left as i32).abs();
                    if a <= b && a <= c {
                        left
                    } else if b <= c {
                        above
                    } else {
                        upper_left
                    }
                }
                _ => return Err(err("PDF_PREDICTOR_FILTER")),
            };
            next.push(x.wrapping_add(d));
        }
        decoded.extend_from_slice(&next);
        previous = next;
    }
    Ok(decoded)
}

#[derive(Clone, Copy)]
enum Entry {
    Free,
    Direct(usize, u16),
    Compressed(u32, usize),
}
struct Document<'a> {
    data: &'a [u8],
    entries: BTreeMap<u32, Entry>,
    trailer: BTreeMap<Vec<u8>, Value>,
    last_xref: usize,
}
impl<'a> Document<'a> {
    fn open(data: &'a [u8]) -> Result<Self> {
        if !data.starts_with(b"%PDF-") {
            return Err(err("PDF_SIGNATURE"));
        }
        let start = data
            .windows(9)
            .rposition(|w| w == b"startxref")
            .ok_or_else(|| err("PDF_XREF_MISSING"))?;
        let mut p = Parser::new(&data[start + 9..]);
        let last = usize::try_from(p.integer()?).map_err(|_| err("PDF_XREF_OFFSET"))?;
        let mut doc = Self {
            data,
            entries: BTreeMap::new(),
            trailer: BTreeMap::new(),
            last_xref: last,
        };
        let mut next = Some(last);
        let mut visited = BTreeSet::new();
        while let Some(offset) = next {
            if !visited.insert(offset) || visited.len() > 64 {
                return Err(err("PDF_XREF_CYCLE"));
            }
            let trailer = doc.xref(offset)?;
            if trailer.contains_key(b"/Encrypt".as_slice()) {
                return Err(err("PROTECTED_CONTENT"));
            }
            if trailer.contains_key(b"/XRefStm".as_slice()) {
                return Err(err("PDF_HYBRID_XREF_UNSUPPORTED"));
            }
            next = trailer
                .get(b"/Prev".as_slice())
                .map(Value::uint)
                .transpose()?
                .map(|v| v as usize);
            for (k, v) in trailer {
                doc.trailer.entry(k).or_insert(v);
            }
        }
        Ok(doc)
    }
    fn insert_xref(&mut self, id: u32, entry: Entry) -> Result<()> {
        if self.entries.len() >= 2_000_000 && !self.entries.contains_key(&id) {
            return Err(err("PDF_XREF_LIMIT"));
        }
        self.entries.entry(id).or_insert(entry);
        Ok(())
    }
    fn xref(&mut self, offset: usize) -> Result<BTreeMap<Vec<u8>, Value>> {
        let mut p = Parser::new(
            self.data
                .get(offset..)
                .ok_or_else(|| err("PDF_XREF_OFFSET"))?,
        );
        p.skip();
        if p.starts(b"xref") {
            p.keyword(b"xref")?;
            loop {
                p.skip();
                if p.starts(b"trailer") {
                    p.keyword(b"trailer")?;
                    break;
                }
                let first = u32::try_from(p.integer()?).map_err(|_| err("PDF_OBJECT_ID"))?;
                let count = u32::try_from(p.integer()?).map_err(|_| err("PDF_XREF_LIMIT"))?;
                if count > 2_000_000 {
                    return Err(err("PDF_XREF_LIMIT"));
                }
                for id in first
                    ..first
                        .checked_add(count)
                        .ok_or_else(|| err("PDF_XREF_LIMIT"))?
                {
                    let off = usize::try_from(p.integer()?).map_err(|_| err("PDF_XREF_OFFSET"))?;
                    let gen = u16::try_from(p.integer()?).map_err(|_| err("PDF_OBJECT_ID"))?;
                    let entry = match p.next()? {
                        b"n" => Entry::Direct(off, gen),
                        b"f" => Entry::Free,
                        _ => return Err(err("PDF_XREF_ENTRY")),
                    };
                    self.insert_xref(id, entry)?;
                }
            }
            return Ok(p.value(0)?.dict()?.clone());
        }
        let (_, _, value) = p.indirect()?;
        let dict = value.dict()?.clone();
        if get(&dict, b"/Type")?.bytes()? != b"/XRef" {
            return Err(err("PDF_XREF_STREAM_TYPE"));
        }
        let widths = get(&dict, b"/W")?
            .arr()?
            .iter()
            .map(Value::uint)
            .collect::<Result<Vec<_>>>()?;
        if widths.len() != 3 || widths.iter().any(|n| *n > 8) {
            return Err(err("PDF_XREF_WIDTH"));
        }
        let record_size = widths.iter().sum::<u64>() as usize;
        if record_size == 0 {
            return Err(err("PDF_XREF_WIDTH"));
        }
        let length = usize::try_from(get(&dict, b"/Length")?.uint()?)
            .map_err(|_| err("PDF_STREAM_RANGE"))?;
        let bytes = inflate(p.stream(length)?, &dict)?;
        let index = if let Some(v) = dict.get(b"/Index".as_slice()) {
            v.arr()?
                .iter()
                .map(Value::uint)
                .collect::<Result<Vec<_>>>()?
        } else {
            vec![0, get(&dict, b"/Size")?.uint()?]
        };
        if index.len() % 2 != 0 {
            return Err(err("PDF_XREF_INDEX"));
        }
        let mut records = bytes.chunks_exact(record_size);
        if !records.remainder().is_empty() {
            return Err(err("PDF_XREF_RECORD"));
        }
        for range in index.as_chunks::<2>().0 {
            let first = u32::try_from(range[0]).map_err(|_| err("PDF_OBJECT_ID"))?;
            let count = u32::try_from(range[1]).map_err(|_| err("PDF_XREF_LIMIT"))?;
            if count > 2_000_000 {
                return Err(err("PDF_XREF_LIMIT"));
            }
            for id in first
                ..first
                    .checked_add(count)
                    .ok_or_else(|| err("PDF_XREF_LIMIT"))?
            {
                let record = records.next().ok_or_else(|| err("PDF_XREF_RECORD"))?;
                let mut pos = 0usize;
                let mut values = [0u64; 3];
                for (i, width) in widths.iter().enumerate() {
                    for x in &record[pos..pos + *width as usize] {
                        values[i] = (values[i] << 8) | *x as u64;
                    }
                    pos += *width as usize;
                }
                if widths[0] == 0 {
                    values[0] = 1;
                }
                let entry = match values[0] {
                    0 => Entry::Free,
                    1 => Entry::Direct(
                        usize::try_from(values[1]).map_err(|_| err("PDF_XREF_OFFSET"))?,
                        u16::try_from(values[2]).map_err(|_| err("PDF_OBJECT_ID"))?,
                    ),
                    2 => Entry::Compressed(
                        u32::try_from(values[1]).map_err(|_| err("PDF_OBJECT_ID"))?,
                        usize::try_from(values[2]).map_err(|_| err("PDF_XREF_INDEX"))?,
                    ),
                    _ => return Err(err("PDF_XREF_ENTRY")),
                };
                self.insert_xref(id, entry)?;
            }
        }
        if records.next().is_some() {
            return Err(err("PDF_XREF_RECORD"));
        }
        Ok(dict)
    }
    fn object(&self, id: u32, gen: u16) -> Result<Value> {
        Ok(self.read_object(id, gen, false)?.0)
    }
    fn read_object(
        &self,
        id: u32,
        gen: u16,
        with_stream: bool,
    ) -> Result<(Value, Option<&'a [u8]>)> {
        match self
            .entries
            .get(&id)
            .ok_or_else(|| err("PDF_OBJECT_MISSING"))?
        {
            Entry::Direct(offset, generation) => {
                if *generation != gen {
                    return Err(err("PDF_OBJECT_GENERATION"));
                }
                let mut p = Parser::new(
                    self.data
                        .get(*offset..)
                        .ok_or_else(|| err("PDF_OBJECT_OFFSET"))?,
                );
                let (found, found_gen, v) = p.indirect()?;
                if found != id || found_gen != gen {
                    return Err(err("PDF_OBJECT_ID"));
                }
                p.skip();
                let stream = if with_stream && p.starts(b"stream") {
                    let length = self.resolve(get(v.dict()?, b"/Length")?)?.uint()?;
                    Some(p.stream(usize::try_from(length).map_err(|_| err("PDF_STREAM_RANGE"))?)?)
                } else {
                    None
                };
                Ok((v, stream))
            }
            Entry::Compressed(stream, index) => {
                if gen != 0 {
                    return Err(err("PDF_OBJECT_GENERATION"));
                }
                let Some(Entry::Direct(offset, generation)) = self.entries.get(stream) else {
                    return Err(err("PDF_OBJECT_STREAM"));
                };
                let mut p = Parser::new(
                    self.data
                        .get(*offset..)
                        .ok_or_else(|| err("PDF_OBJECT_OFFSET"))?,
                );
                let (found, found_gen, value) = p.indirect()?;
                if found != *stream || found_gen != *generation {
                    return Err(err("PDF_OBJECT_ID"));
                }
                let dict = value.dict()?;
                if get(dict, b"/Type")?.bytes()? != b"/ObjStm" {
                    return Err(err("PDF_OBJECT_STREAM"));
                }
                let length = usize::try_from(get(dict, b"/Length")?.uint()?)
                    .map_err(|_| err("PDF_STREAM_RANGE"))?;
                let bytes = inflate(p.stream(length)?, dict)?;
                let n = usize::try_from(get(dict, b"/N")?.uint()?)
                    .map_err(|_| err("PDF_OBJECT_STREAM"))?;
                let first = usize::try_from(get(dict, b"/First")?.uint()?)
                    .map_err(|_| err("PDF_OBJECT_STREAM"))?;
                if *index >= n || n > 1_000_000 || first > bytes.len() {
                    return Err(err("PDF_OBJECT_STREAM"));
                }
                let mut header = Parser::new(&bytes[..first]);
                for i in 0..n {
                    let object_id =
                        u32::try_from(header.integer()?).map_err(|_| err("PDF_OBJECT_ID"))?;
                    let obj_off =
                        usize::try_from(header.integer()?).map_err(|_| err("PDF_OBJECT_OFFSET"))?;
                    if i == *index {
                        if object_id != id {
                            return Err(err("PDF_OBJECT_ID"));
                        }
                        let pos = first
                            .checked_add(obj_off)
                            .ok_or_else(|| err("PDF_OBJECT_OFFSET"))?;
                        return Parser::new(
                            bytes.get(pos..).ok_or_else(|| err("PDF_OBJECT_OFFSET"))?,
                        )
                        .value(0)
                        .map(|value| (value, None));
                    }
                }
                Err(err("PDF_OBJECT_STREAM"))
            }
            Entry::Free => Err(err("PDF_OBJECT_FREE")),
        }
    }
    fn resolve(&self, value: &Value) -> Result<Value> {
        if let Value::Ref(id, gen) = value {
            self.object(*id, *gen)
        } else {
            Ok(value.clone())
        }
    }
    fn pages(&self) -> Result<Vec<Page>> {
        let (id, gen) = get(&self.trailer, b"/Root")?.reference()?;
        let root = self.object(id, gen)?;
        let mut pages = Vec::new();
        self.walk(
            get(root.dict()?, b"/Pages")?.reference()?,
            PageAttributes::default(),
            &mut BTreeSet::new(),
            &mut pages,
            0,
        )?;
        if pages.is_empty() {
            return Err(err("PDF_NO_PAGES"));
        }
        Ok(pages)
    }
    fn walk(
        &self,
        id: (u32, u16),
        inherited: PageAttributes,
        seen: &mut BTreeSet<(u32, u16)>,
        out: &mut Vec<Page>,
        depth: usize,
    ) -> Result<()> {
        if depth > 64 || !seen.insert(id) || out.len() > 100000 {
            return Err(err("PDF_PAGE_TREE"));
        }
        let PageAttributes {
            resources,
            media,
            crop,
            rotation,
        } = inherited;
        let object = self.object(id.0, id.1)?;
        let d = object.dict()?;
        let media = d
            .get(b"/MediaBox".as_slice())
            .map(|v| self.rectangle(v))
            .transpose()?
            .or(media);
        let crop = d
            .get(b"/CropBox".as_slice())
            .map(|v| self.rectangle(v))
            .transpose()?
            .or(crop);
        let rotation = d
            .get(b"/Rotate".as_slice())
            .map(|v| self.resolve(v)?.number().map(|v| v as i64))
            .transpose()?
            .unwrap_or(rotation);
        let typ = get(d, b"/Type")?.bytes()?;
        if typ == b"/Page" {
            let media = media.ok_or_else(|| err("PDF_PAGE_SIZE"))?;
            out.push(Page {
                id,
                media,
                resources,
                bounds: crop.unwrap_or(media),
                rotation,
                dictionary: d.clone(),
            });
        } else if typ == b"/Pages" {
            let resources = if d.contains_key(b"/Resources".as_slice()) {
                Some(id)
            } else {
                resources
            };
            let kids = self.resolve(get(d, b"/Kids")?)?;
            for child in kids.arr()? {
                self.walk(
                    child.reference()?,
                    PageAttributes {
                        resources,
                        media,
                        crop,
                        rotation,
                    },
                    seen,
                    out,
                    depth + 1,
                )?
            }
        } else {
            return Err(err("PDF_PAGE_TYPE"));
        }
        Ok(())
    }
    fn rectangle(&self, v: &Value) -> Result<[f64; 4]> {
        let object = self.resolve(v)?;
        let a = object.arr()?;
        if a.len() != 4 {
            return Err(err("PDF_PAGE_SIZE"));
        }
        let coords = [
            a[0].number()?,
            a[1].number()?,
            a[2].number()?,
            a[3].number()?,
        ];
        if coords[2] <= coords[0] || coords[3] <= coords[1] {
            return Err(err("PDF_PAGE_SIZE"));
        }
        Ok(coords)
    }
}
#[derive(Clone, Copy, Default)]
struct PageAttributes {
    resources: Option<(u32, u16)>,
    media: Option<[f64; 4]>,
    crop: Option<[f64; 4]>,
    rotation: i64,
}
struct Page {
    id: (u32, u16),
    media: [f64; 4],
    resources: Option<(u32, u16)>,
    bounds: [f64; 4],
    rotation: i64,
    dictionary: BTreeMap<Vec<u8>, Value>,
}

pub fn page_count(original: &[u8]) -> Result<usize> {
    Ok(Document::open(original)?.pages()?.len())
}

pub struct Canvas {
    pub width: f64,
    pub height: f64,
    pub operators: String,
}
impl Canvas {
    // The writer's generated operator language is deliberately limited to
    // paths. Locate their actual stroke extents before mapping onto a page.
    fn ink_bounds(&self) -> Result<Option<[f64; 4]>> {
        let mut operands = Vec::<f64>::new();
        let mut width = 1.0f64;
        let mut bounds = None::<[f64; 4]>;
        for token in self.operators.split_whitespace() {
            if let Ok(n) = token.parse::<f64>() {
                if !n.is_finite() {
                    return Err(err("PDF_INK_OPERATORS"));
                }
                operands.push(n);
                continue;
            }
            match token {
                "w" => width = *operands.last().ok_or_else(|| err("PDF_INK_OPERATORS"))?,
                "m" | "l" => {
                    if operands.len() != 2 {
                        return Err(err("PDF_INK_OPERATORS"));
                    }
                    let margin = width / 2.0;
                    let [x, y] = [operands[0], operands[1]];
                    if let Some(b) = bounds.as_mut() {
                        b[0] = b[0].min(x - margin);
                        b[1] = b[1].min(y - margin);
                        b[2] = b[2].max(x + margin);
                        b[3] = b[3].max(y + margin);
                    } else {
                        bounds = Some([x - margin, y - margin, x + margin, y + margin]);
                    }
                }
                _ => {}
            }
            operands.clear();
        }
        Ok(bounds)
    }
}

/// A vector appearance is attached as a printable Stamp annotation. Existing
/// content, searchable text, resources, and annotations are retained.
pub fn overlay(
    original: &[u8],
    ink: &BTreeMap<usize, Vec<Canvas>>,
    expected_pages: Option<usize>,
    choice: Option<&crate::PageChoice>,
    output: &mut (impl Write + Seek),
) -> Result<usize> {
    let doc = Document::open(original)?;
    let mut pages = doc.pages()?;
    if expected_pages.is_some_and(|n| n != pages.len())
        || choice.is_some_and(|c| c.total != pages.len())
    {
        return Err(err("PDF_PAGE_COUNT_MISMATCH"));
    }
    if ink.keys().any(|n| *n >= pages.len()) {
        return Err(err("PDF_ANNOTATION_PAGE_RANGE"));
    }
    if original.len() > 1 << 30 {
        return Err(err("PDF_TOO_LARGE"));
    }
    let mut offsets = BTreeMap::<u32, (usize, u16)>::new();
    let mut next_id = if let Some(pick) = choice {
        subset::write_tree(&doc, &mut pages, &pick.indices, output, &mut offsets)?
    } else {
        output.write_all(original)?;
        output.write_all(b"\n")?;
        doc.entries
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| err("PDF_OBJECT_ID"))?
    };
    for (index, page) in pages.iter().enumerate() {
        if choice.is_some_and(|c| c.indices.binary_search(&index).is_err()) {
            continue;
        }
        let Some(canvases) = ink.get(&index) else {
            if choice.is_some() {
                let mut data = Vec::new();
                Value::Dict(page.dictionary.clone()).write(&mut data)?;
                object(output, &mut offsets, page.id, &data)?;
            }
            continue;
        };
        let [x0, y0, x1, y1] = page.bounds;
        let width = x1 - x0;
        let height = y1 - y0;
        let rotation = page.rotation.rem_euclid(360);
        if ![0, 90, 180, 270].contains(&rotation) {
            return Err(err("PDF_PAGE_ROTATION"));
        }
        let display_size = if rotation == 90 || rotation == 270 {
            (height, width)
        } else {
            (width, height)
        };
        let mut appearance = String::new();
        use std::fmt::Write as _;
        for canvas in canvases {
            if canvas.width <= 0.0 || canvas.height <= 0.0 {
                return Err(err("PDF_CANVAS_SIZE"));
            }
            let scale = (display_size.0 / canvas.width).max(display_size.1 / canvas.height);
            let ox = (display_size.0 - canvas.width * scale) / 2.0;
            let oy = (display_size.1 - canvas.height * scale) / 2.0;
            if let Some([left, top, right, bottom]) = canvas.ink_bounds()? {
                if ox + left * scale < -0.01
                    || oy + top * scale < -0.01
                    || ox + right * scale > display_size.0 + 0.01
                    || oy + bottom * scale > display_size.1 + 0.01
                {
                    return Err(err("PDF_INK_OUTSIDE_PAGE"));
                }
            }
            // Apply display-to-raw rotation then the top-to-bottom NMDL transform.
            let rotation_matrix = match rotation {
                0 => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                90 => [0.0, 1.0, -1.0, 0.0, width, 0.0],
                180 => [-1.0, 0.0, 0.0, -1.0, width, height],
                270 => [0.0, -1.0, 1.0, 0.0, 0.0, height],
                _ => unreachable!(),
            };
            writeln!(
                appearance,
                "q {} {} {} {} {} {} cm {scale:.8} 0 0 -{scale:.8} {ox:.8} {:.8} cm 1 J 1 j",
                rotation_matrix[0],
                rotation_matrix[1],
                rotation_matrix[2],
                rotation_matrix[3],
                rotation_matrix[4],
                rotation_matrix[5],
                display_size.1 - oy
            )?;
            appearance.push_str(&canvas.operators);
            appearance.push_str("\nQ\n");
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(appearance.as_bytes())?;
        let stream = encoder.finish()?;
        let form = next_id;
        next_id = next_id.checked_add(1).ok_or_else(|| err("PDF_OBJECT_ID"))?;
        let mut form_data=format!("<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 {width:.6} {height:.6}] /Resources << /ExtGState << /Highlight << /CA 0.2 /ca 0.2 >> >> >> /Length {} /Filter /FlateDecode >>\nstream\n",stream.len()).into_bytes();
        form_data.extend_from_slice(&stream);
        form_data.extend_from_slice(b"\nendstream");
        object(output, &mut offsets, (form, 0), &form_data)?;
        let annotation = next_id;
        next_id = next_id.checked_add(1).ok_or_else(|| err("PDF_OBJECT_ID"))?;
        object(output,&mut offsets,(annotation,0),format!("<< /Type /Annot /Subtype /Stamp /Rect [{x0:.6} {y0:.6} {x1:.6} {y1:.6}] /F 4 /AP << /N {form} 0 R >> /P {} {} R >>",page.id.0,page.id.1).as_bytes())?;
        let mut fields = page.dictionary.clone();
        let mut annots = if let Some(v) = fields.get(b"/Annots".as_slice()) {
            doc.resolve(v)?.arr()?.to_vec()
        } else {
            Vec::new()
        };
        annots.push(Value::Ref(annotation, 0));
        fields.insert(b"/Annots".to_vec(), Value::Array(annots));
        let mut value = Vec::new();
        Value::Dict(fields).write(&mut value)?;
        object(output, &mut offsets, page.id, &value)?;
    }
    if offsets.is_empty() {
        return Ok(pages.len());
    }
    let xref = output.stream_position()?;
    output.write_all(b"xref\n")?;
    if choice.is_some() {
        write!(output, "0 {next_id}\n0000000000 65535 f \n")?;
    }
    for (id, (off, gen)) in offsets {
        if choice.is_none() {
            writeln!(output, "{id} 1")?;
        }
        writeln!(output, "{off:010} {gen:05} n ")?;
    }
    let mut trailer = Vec::new();
    write!(trailer, "trailer\n<< /Size {next_id}")?;
    if choice.is_none() {
        write!(trailer, " /Prev {}", doc.last_xref)?;
    }
    trailer.extend_from_slice(b" /Root ");
    if choice.is_some() {
        trailer.extend_from_slice(b"1 0 R");
    } else {
        get(&doc.trailer, b"/Root")?.write(&mut trailer)?;
        for key in [b"/Info".as_slice(), b"/ID".as_slice()] {
            if let Some(v) = doc.trailer.get(key) {
                trailer.push(b' ');
                trailer.extend_from_slice(key);
                trailer.push(b' ');
                v.write(&mut trailer)?;
            }
        }
    }
    write!(trailer, " >>\nstartxref\n{xref}\n%%EOF\n")?;
    output.write_all(&trailer)?;
    if output.stream_position()? > 1 << 30 {
        return Err(err("PDF_TOO_LARGE"));
    }
    Ok(choice.map_or(pages.len(), |c| c.indices.len()))
}
fn object(
    output: &mut (impl Write + Seek),
    offsets: &mut BTreeMap<u32, (usize, u16)>,
    id: (u32, u16),
    data: &[u8],
) -> Result<()> {
    let offset = usize::try_from(output.stream_position()?).map_err(|_| err("PDF_TOO_LARGE"))?;
    offsets.insert(id.0, (offset, id.1));
    writeln!(output, "{} {} obj", id.0, id.1)?;
    output.write_all(data)?;
    output.write_all(b"\nendobj\n")?;
    if output.stream_position()? > 1 << 30 {
        return Err(err("PDF_TOO_LARGE"));
    }
    Ok(())
}

#[test]
fn ink_requires_finite_operands() {
    for value in ["NaN", "inf", "-inf", "1e999"] {
        let canvas = Canvas {
            width: 10.,
            height: 10.,
            operators: format!("{value} 2 m"),
        };
        assert!(canvas.ink_bounds().is_err());
    }
}
