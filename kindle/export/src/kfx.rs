use crate::{err, ion, Result};
use std::collections::{BTreeMap, BTreeSet};

pub struct Entity<'a> {
    pub id: u32,
    pub kind: u32,
    pub payload: &'a [u8],
}

fn span(data: &[u8], offset: u64, length: u64) -> Result<&[u8]> {
    let start = usize::try_from(offset).map_err(|_| err("KFX_RANGE"))?;
    let end = start
        .checked_add(usize::try_from(length).map_err(|_| err("KFX_RANGE"))?)
        .ok_or_else(|| err("KFX_RANGE"))?;
    data.get(start..end).ok_or_else(|| err("KFX_RANGE"))
}

fn le(data: &[u8]) -> u64 {
    data.iter()
        .enumerate()
        .fold(0, |a, (i, b)| a | (*b as u64) << (8 * i))
}

fn parameter(info: &ion::Value, id: u64, default: Option<u64>) -> Result<u64> {
    if let Some(value) = info.get(id) {
        u64::try_from(value.int()?).map_err(|_| err("KFX_PARAMETER"))
    } else {
        default.ok_or_else(|| err("KFX_PARAMETER"))
    }
}

fn plain(info: &ion::Value) -> Result<()> {
    if parameter(info, 411, Some(0))? != 0 {
        return Err(err("PROTECTED_CONTENT"));
    }
    if parameter(info, 410, Some(0))? != 0 {
        return Err(err("KFX_UNSUPPORTED_COMPRESSION"));
    }
    Ok(())
}

fn container_header(data: &[u8]) -> Result<(&[u8], ion::Value)> {
    if data.starts_with(b"\xeaDRMION\xee") {
        return Err(err("PROTECTED_CONTENT"));
    }
    if !data.starts_with(b"CONT") || data.len() < 18 {
        return Err(err("KFX_SIGNATURE"));
    }
    if ![1, 2].contains(&le(&data[4..6])) {
        return Err(err("KFX_VERSION"));
    }
    let header_len = le(&data[6..10]);
    if header_len < 18 {
        return Err(err("KFX_HEADER"));
    }
    let header = span(data, 0, header_len)?;
    let info = ion::parse(span(header, le(&data[10..14]), le(&data[14..18]))?)?;
    plain(&info)?;
    Ok((header, info))
}

pub fn entities(data: &[u8]) -> Result<Vec<Entity<'_>>> {
    let (header, info) = container_header(data)?;
    let header_len = header.len() as u64;
    let index = span(
        header,
        parameter(&info, 413, None)?,
        parameter(&info, 414, None)?,
    )?;
    if index.len() % 24 != 0 {
        return Err(err("KFX_INDEX"));
    }
    let mut result = Vec::new();
    for entry in index.as_chunks::<24>().0 {
        let id = le(&entry[..4]) as u32;
        let kind = le(&entry[4..8]) as u32;
        let start = header_len
            .checked_add(le(&entry[8..16]))
            .ok_or_else(|| err("KFX_RANGE"))?;
        let entity = span(data, start, le(&entry[16..24]))?;
        if !entity.starts_with(b"ENTY") || entity.len() < 10 || le(&entity[4..6]) != 1 {
            return Err(err("KFX_ENTITY_HEADER"));
        }
        let len = le(&entity[6..10]);
        if len < 10 || len > entity.len() as u64 {
            return Err(err("KFX_ENTITY_HEADER"));
        }
        let entity_info = ion::parse(span(entity, 10, len - 10)?)?;
        plain(&entity_info)?;
        let payload = &entity[len as usize..];
        if payload.starts_with(b"\xeaDRMION\xee") {
            return Err(err("PROTECTED_CONTENT"));
        }
        result.push(Entity { id, kind, payload });
    }
    Ok(result)
}

pub fn original_pdf(data: &[u8]) -> Result<&[u8]> {
    let resources = entities(data)?;
    let mut pdf = resources
        .iter()
        .filter(|item| item.kind == 417 && item.payload.starts_with(b"%PDF-"));
    let one = pdf.next().ok_or_else(|| err("KFX_NO_EMBEDDED_PDF"))?;
    if pdf.next().is_some() {
        return Err(err("KFX_AMBIGUOUS_PDF"));
    }
    if !one
        .payload
        .windows(5)
        .rev()
        .take(1024)
        .any(|p| p == b"%%EOF")
    {
        return Err(err("KFX_INCOMPLETE_PDF"));
    }
    // Output is the original resource bytes; further PDF validation or annotation
    // processing is separate. Refuse encrypted PDF dictionaries here.
    if one.payload.windows(8).any(|s| s == b"/Encrypt") {
        return Err(err("PROTECTED_CONTENT"));
    }
    Ok(one.payload)
}

/// Exact page boundaries as declared by a KFX section-position map.
/// The interval is half-open in original book position IDs.
#[derive(Debug)]
pub struct PageRange {
    pub start: u64,
    pub end: u64,
}

fn value_of(entity: &Entity<'_>) -> Result<ion::Value> {
    match ion::parse(entity.payload)? {
        ion::Value::Annot(ids, value) if ids == [entity.kind as u64] => Ok(*value),
        ion::Value::Annot(_, _) => Err(err("KFX_FRAGMENT_ANNOTATION")),
        value => Ok(value),
    }
}

fn section_id(value: &ion::Value) -> Result<u32> {
    match value {
        ion::Value::Sym(id) => u32::try_from(*id).map_err(|_| err("KFX_SECTION_ID")),
        _ => Err(err("KFX_SECTION_ID")),
    }
}

fn field(value: &ion::Value, id: u64) -> Result<&ion::Value> {
    value.get(id).ok_or_else(|| err("KFX_POSITION_FIELD"))
}

pub fn page_ranges(data: &[u8]) -> Result<Vec<PageRange>> {
    let entities = entities(data)?;
    let roots: Vec<_> = entities.iter().filter(|e| e.kind == 538).collect();
    let maps: Vec<_> = entities.iter().filter(|e| e.kind == 265).collect();
    if roots.len() != 1 || maps.len() != 1 {
        return Err(err("KFX_POSITION_MAP_MISSING"));
    }
    let root = value_of(roots[0])?;
    let map = value_of(maps[0])?;
    let mut ordered = Vec::new();
    for reading_order in field(&root, 169)?.list()? {
        for id in field(reading_order, 170)?.list()? {
            let id = section_id(id)?;
            if ordered.contains(&id) {
                return Err(err("KFX_DUPLICATE_SECTION"));
            }
            ordered.push(id);
        }
    }
    let mut ranges = Vec::new();
    let mut last_end = 0u64;
    if let Some(entries) = map.get(181) {
        for (i, item) in entries.list()?.iter().enumerate() {
            let id = section_id(field(item, 174)?)?;
            if ordered.get(i) != Some(&id) {
                return Err(err("KFX_POSITION_ORDER"));
            }
            let start =
                u64::try_from(field(item, 184)?.int()?).map_err(|_| err("KFX_POSITION_RANGE"))?;
            let length =
                u64::try_from(field(item, 144)?.int()?).map_err(|_| err("KFX_POSITION_RANGE"))?;
            let end = start
                .checked_add(length)
                .ok_or_else(|| err("KFX_POSITION_RANGE"))?;
            if length == 0 || start != last_end {
                return Err(err("KFX_POSITION_RANGE"));
            }
            let section_map = entities
                .iter()
                .filter(|e| e.kind == 609 && e.id == id)
                .collect::<Vec<_>>();
            if section_map.len() != 1 {
                return Err(err("KFX_SECTION_MAP_MISSING"));
            }
            let section_map = value_of(section_map[0])?;
            if section_id(field(&section_map, 174)?)? != id {
                return Err(err("KFX_POSITION_ORDER"));
            }
            let mut covered = 0u64;
            for entry in field(&section_map, 181)?.list()? {
                let size = match entry {
                    ion::Value::List(values) if values.len() == 2 || values.len() == 3 => {
                        values[0].int()?
                    }
                    ion::Value::Struct(_) => field(entry, 184)?.int()?,
                    ion::Value::Int(n) => *n,
                    _ => return Err(err("KFX_SECTION_MAP_ENTRY")),
                };
                covered = covered
                    .checked_add(u64::try_from(size).map_err(|_| err("KFX_POSITION_RANGE"))?)
                    .ok_or_else(|| err("KFX_POSITION_RANGE"))?;
            }
            if covered != length {
                return Err(err("KFX_SECTION_MAP_LENGTH"));
            }
            ranges.push(PageRange { start, end });
            last_end = end;
        }
    } else {
        return Err(err("KFX_LEGACY_POSITION_MAP_UNSUPPORTED"));
    }
    if ranges.len() != ordered.len() || ranges.is_empty() {
        return Err(err("KFX_POSITION_ORDER"));
    }
    Ok(ranges)
}

#[derive(Clone, Debug)]
pub struct TextSpan {
    pub section: usize,
    pub start: u64,
    pub end: u64,
    pub text: String,
}
#[derive(Clone, Debug)]
struct ElementSpan {
    pid: u64,
    length: u64,
    eid: u64,
    offset: u64,
}
fn symbol_number(value: &ion::Value) -> Result<u64> {
    match value {
        ion::Value::Sym(id) => Ok(*id),
        ion::Value::Int(id) => u64::try_from(*id).map_err(|_| err("KFX_ELEMENT_ID")),
        _ => Err(err("KFX_ELEMENT_ID")),
    }
}
fn section_spans(value: &ion::Value, start: u64, length: u64) -> Result<Vec<ElementSpan>> {
    let mut spans = Vec::new();
    let mut previous = (0u64, 0u64, 0u64);
    let mut first = true;
    for item in field(value, 181)?.list()? {
        let (delta, eid, offset) = match item {
            ion::Value::List(a) if a.len() == 2 || a.len() == 3 => (
                a[0].int()?,
                symbol_number(&a[1])?,
                if a.len() == 3 { a[2].int()? } else { 0 },
            ),
            ion::Value::Struct(_) => (
                field(item, 184)?.int()?,
                symbol_number(field(item, 185)?)?,
                item.get(143).map(ion::Value::int).transpose()?.unwrap_or(0),
            ),
            ion::Value::Int(n) => (
                *n,
                previous
                    .1
                    .checked_add(1)
                    .ok_or_else(|| err("KFX_ELEMENT_ID"))?,
                0,
            ),
            _ => return Err(err("KFX_SECTION_MAP_ENTRY")),
        };
        let delta = u64::try_from(delta).map_err(|_| err("KFX_POSITION_RANGE"))?;
        let offset = u64::try_from(offset).map_err(|_| err("KFX_POSITION_RANGE"))?;
        let pid = previous
            .0
            .checked_add(delta)
            .ok_or_else(|| err("KFX_POSITION_RANGE"))?;
        if first && pid != 0 {
            return Err(err("KFX_SECTION_MAP_START"));
        }
        if !first && delta > 0 {
            spans.push(ElementSpan {
                pid: start
                    .checked_add(previous.0)
                    .ok_or_else(|| err("KFX_POSITION_RANGE"))?,
                length: delta,
                eid: previous.1,
                offset: previous.2,
            });
        }
        if pid > length {
            return Err(err("KFX_SECTION_MAP_LENGTH"));
        }
        previous = (pid, eid, offset);
        first = false;
    }
    if previous.0 != length || previous.1 != 0 {
        return Err(err("KFX_SECTION_MAP_END"));
    }
    Ok(spans)
}

#[derive(Default)]
struct TextBudget {
    bytes: usize,
    visits: usize,
    active: BTreeSet<(u32, usize)>,
}

impl TextBudget {
    fn append(&mut self, out: &mut String, s: &str) -> Result<()> {
        if s.len() > 32 * 1024 * 1024 - self.bytes {
            return Err(err("KFX_TEXT_LIMIT"));
        }
        self.bytes += s.len();
        out.push_str(s);
        Ok(())
    }
}

struct TextReader {
    fragments: BTreeMap<(u32, u32), ion::Value>,
    used: BTreeSet<(u32, u32)>,
    texts: BTreeMap<u64, String>,
    image_count: usize,
    budget: TextBudget,
    image_refs: BTreeMap<u64, u32>,
}
impl TextReader {
    fn fragment(&mut self, kind: u32, id: u32, depth: usize) -> Result<()> {
        if !self.used.insert((kind, id)) {
            return Err(err("KFX_DUPLICATE_TEXT_REFERENCE"));
        }
        let value = self
            .fragments
            .get(&(kind, id))
            .ok_or_else(|| err("KFX_TEXT_FRAGMENT_MISSING"))?
            .clone();
        self.walk(&value, None, depth + 1)
    }
    fn text_value(
        fragments: &BTreeMap<(u32, u32), ion::Value>,
        value: &ion::Value,
        out: &mut String,
        budget: &mut TextBudget,
        depth: usize,
    ) -> Result<()> {
        if depth > 64 {
            return Err(err("KFX_TEXT_DEPTH"));
        }
        // Empty fragments can also be referenced repeatedly.
        budget.visits += 1;
        if budget.visits > 2_000_000 {
            return Err(err("KFX_TEXT_LIMIT"));
        }
        match value {
            ion::Value::Text(s) => budget.append(out, s),
            ion::Value::List(items) => {
                for item in items {
                    Self::text_value(fragments, item, out, budget, depth + 1)?;
                }
                Ok(())
            }
            ion::Value::Struct(_) => {
                let id = u32::try_from(symbol_number(field(value, 4)?)?)
                    .map_err(|_| err("KFX_TEXT_REFERENCE"))?;
                let index = usize::try_from(field(value, 403)?.int()?)
                    .map_err(|_| err("KFX_TEXT_REFERENCE"))?;
                let fragment = fragments
                    .get(&(145, id))
                    .ok_or_else(|| err("KFX_TEXT_FRAGMENT_MISSING"))?;
                let entries = field(fragment, 146)?.list()?;
                let entry = entries
                    .get(index)
                    .ok_or_else(|| err("KFX_TEXT_REFERENCE"))?;
                if !budget.active.insert((id, index)) {
                    return Err(err("KFX_TEXT_CYCLE"));
                }
                let result = Self::text_value(fragments, entry, out, budget, depth + 1);
                budget.active.remove(&(id, index));
                result
            }
            _ => Err(err("KFX_TEXT_CONTENT")),
        }
    }
    fn walk(&mut self, value: &ion::Value, element: Option<u64>, depth: usize) -> Result<()> {
        if depth > 128 {
            return Err(err("KFX_TEXT_DEPTH"));
        }
        match value {
            ion::Value::Annot(_, v) => self.walk(v, element, depth + 1),
            ion::Value::List(items) => {
                for item in items {
                    self.walk(item, element, depth + 1)?;
                }
                Ok(())
            }
            ion::Value::Sym(id) => self.fragment(
                608,
                u32::try_from(*id).map_err(|_| err("KFX_TEXT_REFERENCE"))?,
                depth,
            ),
            ion::Value::Struct(_) => {
                let eid = value
                    .get(155)
                    .or_else(|| value.get(598))
                    .map(symbol_number)
                    .transpose()?
                    .or(element);
                if let Some(ion::Value::Sym(kind @ (271 | 272 | 274))) = value.get(159) {
                    self.image_count += 1;
                    if *kind != 271 {
                        return Err(err("KFX_REFLOW_IMAGE_TYPE_UNSUPPORTED"));
                    }
                    let eid = eid.ok_or_else(|| err("KFX_IMAGE_WITHOUT_ELEMENT"))?;
                    let resource = u32::try_from(symbol_number(field(value, 175)?)?)
                        .map_err(|_| err("KFX_IMAGE_REFERENCE"))?;
                    if self.image_refs.insert(eid, resource).is_some() {
                        return Err(err("KFX_DUPLICATE_IMAGE_ELEMENT"));
                    }
                }
                if let Some(text) = value.get(145) {
                    let eid = eid.ok_or_else(|| err("KFX_TEXT_WITHOUT_ELEMENT"))?;
                    let mut output = String::new();
                    Self::text_value(&self.fragments, text, &mut output, &mut self.budget, 0)?;
                    let text = output;
                    if !text.is_empty() && self.texts.insert(eid, text).is_some() {
                        return Err(err("KFX_DUPLICATE_TEXT_ELEMENT"));
                    }
                }
                if let Some(layout) = value.get(141) {
                    self.walk(layout, eid, depth + 1)?;
                }
                if let Some(content) = value.get(146) {
                    self.walk(content, eid, depth + 1)?;
                }
                if let Some(story) = value.get(176) {
                    // Story fragments have their self-identification field but
                    // no content type. Only references inside content are followed.
                    if value.get(141).is_some() || value.get(159).is_some() {
                        self.fragment(
                            259,
                            u32::try_from(symbol_number(story)?)
                                .map_err(|_| err("KFX_TEXT_REFERENCE"))?,
                            depth,
                        )?;
                    }
                }
                if let Some(conditional) = value.get(171) {
                    if !matches!(conditional, ion::Value::Null) {
                        return Err(err("KFX_CONDITIONAL_TEXT_UNSUPPORTED"));
                    }
                }
                Ok(())
            }
            ion::Value::Text(text) => {
                let eid = element.ok_or_else(|| err("KFX_TEXT_WITHOUT_ELEMENT"))?;
                self.budget.append(self.texts.entry(eid).or_default(), text)
            }
            ion::Value::Null => Ok(()),
            ion::Value::Int(_) => Err(err("KFX_TEXT_LAYOUT_INT")),
            ion::Value::Bool(_) => Err(err("KFX_TEXT_LAYOUT_BOOL")),
            ion::Value::Num(_) => Err(err("KFX_TEXT_LAYOUT_NUMBER")),
            ion::Value::Blob(_) => Err(err("KFX_TEXT_LAYOUT_BLOB")),
        }
    }
}

pub struct ImageSpan {
    pub section: usize,
    pub pid: u64,
    pub resource_id: u32,
}
pub struct ReflowBook {
    pub spans: Vec<TextSpan>,
    pub image_count: usize,

    pub images: Vec<ImageSpan>,
    pub sections: usize,
}
pub fn reflow_book(data: &[u8]) -> Result<ReflowBook> {
    let entities = entities(data)?;
    let mut reader = TextReader {
        fragments: BTreeMap::new(),
        used: BTreeSet::new(),
        texts: BTreeMap::new(),
        image_count: 0,
        budget: TextBudget::default(),
        image_refs: BTreeMap::new(),
    };
    for entity in &entities {
        if [538, 260, 259, 608, 145, 265, 609].contains(&entity.kind)
            && reader
                .fragments
                .insert((entity.kind, entity.id), value_of(entity)?)
                .is_some()
        {
            return Err(err("KFX_DUPLICATE_FRAGMENT"));
        }
    }
    let root = reader
        .fragments
        .iter()
        .find(|((k, _), _)| *k == 538)
        .ok_or_else(|| err("KFX_READING_ORDER_MISSING"))?
        .1
        .clone();
    let map = reader
        .fragments
        .iter()
        .find(|((k, _), _)| *k == 265)
        .ok_or_else(|| err("KFX_POSITION_MAP_MISSING"))?
        .1
        .clone();
    let mut ordered = Vec::new();
    for order in field(&root, 169)?.list()? {
        for id in field(order, 170)?.list()? {
            let id = section_id(id)?;
            if ordered.contains(&id) {
                return Err(err("KFX_DUPLICATE_SECTION"));
            }
            ordered.push(id);
        }
    }
    let map_order = field(&map, 181)?.list()?;
    if map_order.len() != ordered.len() {
        return Err(err("KFX_POSITION_ORDER"));
    }
    let mut spans = Vec::new();
    let mut images = Vec::new();
    let mut previous_end = 0u64;
    for (section, item) in map_order.iter().enumerate() {
        let id = section_id(field(item, 174)?)?;
        if ordered[section] != id {
            return Err(err("KFX_POSITION_ORDER"));
        }
        let start =
            u64::try_from(field(item, 184)?.int()?).map_err(|_| err("KFX_POSITION_RANGE"))?;
        let length =
            u64::try_from(field(item, 144)?.int()?).map_err(|_| err("KFX_POSITION_RANGE"))?;
        if start != previous_end || length == 0 {
            return Err(err("KFX_POSITION_RANGE"));
        }
        previous_end = start
            .checked_add(length)
            .ok_or_else(|| err("KFX_POSITION_RANGE"))?;
        let pos = reader
            .fragments
            .get(&(609, id))
            .ok_or_else(|| err("KFX_SECTION_MAP_MISSING"))?;
        let element_spans = section_spans(pos, start, length)?;
        reader.texts.clear();
        reader.image_refs.clear();
        reader.fragment(260, id, 0)?;
        let mut covered = BTreeMap::<u64, u64>::new();
        for element_span in element_spans {
            if let Some(resource) = reader.image_refs.remove(&element_span.eid) {
                images.push(ImageSpan {
                    section,
                    pid: element_span.pid,
                    resource_id: resource,
                });
            }
            let Some(text) = reader.texts.get(&element_span.eid) else {
                continue;
            };
            let chars: Vec<char> = text.chars().collect();
            if chars.iter().any(|c| *c as u32 > 0xffff) {
                return Err(err("KFX_SUPPLEMENTARY_TEXT_UNSUPPORTED"));
            }
            let offset =
                usize::try_from(element_span.offset).map_err(|_| err("KFX_TEXT_OFFSET"))?;
            let length =
                usize::try_from(element_span.length).map_err(|_| err("KFX_TEXT_LENGTH"))?;
            let end = offset
                .checked_add(length)
                .ok_or_else(|| err("KFX_TEXT_LENGTH"))?;
            // Structural markers may occupy extra positions at the end of an
            // element; never guess an interior offset.
            if offset >= chars.len() {
                if covered.get(&element_span.eid).copied().unwrap_or(0) == chars.len() as u64 {
                    continue;
                }
                return Err(err("KFX_TEXT_POSITION_MISMATCH_LENGTH"));
            }
            let end = end.min(chars.len());
            let expected = *covered.get(&element_span.eid).unwrap_or(&0);
            if (offset as u64) < expected {
                return Err(err("KFX_TEXT_POSITION_OVERLAP"));
            }
            if (offset as u64) > expected {
                // KFX can assign a discontinuous element offset (for example
                // around non-positioned source characters). Keep the text in
                // the reading sequence, but assign no guessed PID to it.
                spans.push(TextSpan {
                    section,
                    start: element_span.pid,
                    end: element_span.pid,
                    text: chars[expected as usize..offset].iter().collect(),
                });
            }
            covered.insert(element_span.eid, end as u64);
            if offset < end {
                spans.push(TextSpan {
                    section,
                    start: element_span.pid,
                    end: element_span.pid + (end - offset) as u64,
                    text: chars[offset..end].iter().collect(),
                });
            }
        }
        if !reader.image_refs.is_empty() {
            return Err(err("KFX_IMAGE_POSITION_MISSING"));
        }
        if let Some((eid, text)) = reader.texts.iter().find(|(eid, text)| {
            covered.get(eid).copied().unwrap_or(0) != text.chars().count() as u64
        }) {
            return Err(err(&format!(
                "KFX_TEXT_POSITION_MISMATCH_COVERED_{}_{}",
                covered.get(eid).copied().unwrap_or(0),
                text.chars().count()
            )));
        }
    }
    if spans.is_empty() {
        return Err(err("KFX_NO_TEXT"));
    }
    Ok(ReflowBook {
        spans,
        image_count: reader.image_count,
        images,
        sections: ordered.len(),
    })
}

pub fn symbols(data: &[u8]) -> Result<BTreeMap<String, u32>> {
    let (head, info) = container_header(data)?;
    let len = parameter(&info, 416, Some(0))?;
    if len == 0 {
        return Ok(BTreeMap::new());
    }
    let offset = parameter(&info, 415, None)?;
    let ion::Value::Annot(annotation, value) = ion::parse(span(head, offset, len)?)? else {
        return Err(err("KFX_SYMBOL_TABLE"));
    };
    if annotation != [3] {
        return Err(err("KFX_SYMBOL_TABLE"));
    }
    let mut count = 9u32;
    if let Some(imports) = value.get(6) {
        for item in imports.list()? {
            if field(item, 4)?.text()? != "YJ_symbols" {
                return Err(err("KFX_SYMBOL_IMPORT"));
            }
            count = count
                .checked_add(
                    u32::try_from(field(item, 8)?.int()?)
                        .map_err(|_| err("KFX_SYMBOL_TABLE"))?
                        .checked_sub(9)
                        .ok_or_else(|| err("KFX_SYMBOL_TABLE"))?,
                )
                .ok_or_else(|| err("KFX_SYMBOL_TABLE"))?;
        }
    }
    let mut symbols = BTreeMap::new();
    if let Some(local) = value.get(7) {
        for item in local.list()? {
            count = count
                .checked_add(1)
                .ok_or_else(|| err("KFX_SYMBOL_TABLE"))?;
            if let ion::Value::Text(name) = item {
                symbols.insert(name.clone(), count);
            }
        }
    }
    Ok(symbols)
}
pub fn raw_image<'a>(
    entities: &[Entity<'a>],
    symbols: &BTreeMap<String, u32>,
    resource_id: u32,
) -> Result<&'a [u8]> {
    let resource = entities
        .iter()
        .find(|e| e.kind == 164 && e.id == resource_id)
        .ok_or_else(|| err("KFX_IMAGE_RESOURCE_MISSING"))?;
    let resource = value_of(resource)?;
    if resource.get(636).is_some() {
        return Err(err("KFX_IMAGE_TILES_UNSUPPORTED"));
    }
    let location = match field(&resource, 165)? {
        ion::Value::Text(name) => *symbols
            .get(name)
            .ok_or_else(|| err("KFX_IMAGE_LOCATION_MISSING"))?,
        value => u32::try_from(symbol_number(value)?).map_err(|_| err("KFX_IMAGE_REFERENCE"))?,
    };
    let media = entities
        .iter()
        .find(|e| e.kind == 417 && e.id == location)
        .ok_or_else(|| err("KFX_IMAGE_DATA_MISSING"))?;
    Ok(media.payload)
}

#[test]
fn text_references_allow_reuse_but_bound_expansion() {
    use ion::Value::{Int, List, Struct, Sym, Text};
    let reference = Struct(BTreeMap::from([(4, Sym(7)), (403, Int(0))]));
    let container =
        |entry| BTreeMap::from([((145, 7), Struct(BTreeMap::from([(146, List(vec![entry]))])))]);
    let mut budget = TextBudget::default();
    let mut out = String::new();
    assert!(TextReader::text_value(
        &container(reference.clone()),
        &reference,
        &mut out,
        &mut budget,
        0
    )
    .is_err());
    let repeated = List(vec![reference.clone(), reference]);
    let fragments = container(Text("ok".into()));
    TextReader::text_value(&fragments, &repeated, &mut out, &mut budget, 0).unwrap();
    assert_eq!(out, "okok");
    budget.bytes = 32 * 1024 * 1024 - 1;
    assert!(TextReader::text_value(&fragments, &repeated, &mut out, &mut budget, 0).is_err());
    assert_eq!(out, "okok");
}
