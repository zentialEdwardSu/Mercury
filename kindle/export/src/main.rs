mod ion;
mod kfx;
mod pdf;
mod pdf_overlay;
mod preview;
mod raster;
mod reflow;
#[path = "../../selection.rs"]
mod selection;
mod sqlite;
use ion::Value as V;
use sqlite::Cell;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn err(s: &str) -> Box<dyn std::error::Error> {
    s.to_owned().into()
}
fn req(v: &V, k: u64) -> Result<&V> {
    v.get(k).ok_or_else(|| err("MISSING_FIELD"))
}
fn read_input(path: impl AsRef<Path>) -> Result<Vec<u8>> {
    use std::io::Read;
    const LIMIT: u64 = 256 * 1024 * 1024;
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(err("INPUT_SIZE_LIMIT"));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(err("INPUT_SIZE_LIMIT"));
    }
    Ok(bytes)
}
fn diagnose(path: &Path) -> Result<()> {
    let db = sqlite::Database::open(read_input(path)?)?;
    let actions = db.table("local_action_fragments")?.unwrap_or_default();
    let fragments = db.table("fragments")?.unwrap_or_default().len();
    let deltas = db.table("local_delta_fragments")?.unwrap_or_default().len();
    let mut forms = BTreeMap::<String, usize>::new();
    for row in &actions {
        let form = if row.len() != 3 {
            "schema".to_string()
        } else if let Ok(b) = row[2].blob() {
            if b.starts_with(&[0xe0, 1, 0, 0xea]) {
                match ion::parse(b) {
                    Ok(V::Annot(ids, v)) => format!("annotation_{:?}_{}", ids, shape(&v)),
                    Ok(v) => shape(&v),
                    Err(_) => "invalid_ion".to_string(),
                }
            } else if b.starts_with(b"\xeaDRMION\xee") {
                "protected".into()
            } else if b.is_empty() {
                "empty".into()
            } else {
                "unknown_binary".into()
            }
        } else {
            "non_blob".into()
        };
        *forms.entry(form).or_default() += 1;
    }
    let format = forms
        .iter()
        .map(|(s, n)| format!("\"{}\":{n}", s))
        .collect::<Vec<_>>()
        .join(",");
    println!(
        "{{\"fragments\":{},\"delta_fragments\":{},\"actions\":{},\"action_forms\":{{{format}}}}}",
        fragments,
        deltas,
        actions.len()
    );
    Ok(())
}
fn shape(v: &V) -> String {
    match v {
        V::Struct(fields) => format!(
            "fields_{}",
            fields
                .keys()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("_")
        ),
        V::List(_) => "list".into(),
        V::Annot(n, v) => format!("annotated_{:?}_{}", n, shape(v)),
        V::Null => "null".into(),
        V::Text(_) => "text".into(),
        V::Sym(_) => "symbol".into(),
        V::Int(_) => "int".into(),
        V::Num(_) => "number".into(),
        V::Blob(_) => "blob".into(),
        V::Bool(_) => "bool".into(),
    }
}
fn check_nbk_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-journal", "-wal"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        if fs::metadata(side).is_ok_and(|m| m.len() > 0) {
            return Err(err("NBK_PENDING_TRANSACTION"));
        }
    }
    Ok(())
}
fn read_nbk(path: &Path, diagnostic_only: bool) -> Result<Notebook> {
    check_nbk_sidecars(path)?;
    let before = fs::metadata(path)?;
    let bytes = read_input(path)?;
    check_nbk_sidecars(path)?;
    let after = fs::metadata(path)?;
    if before.len() != after.len()
        || before.modified()? != after.modified()?
        || bytes.len() as u64 != after.len()
    {
        return Err(err("NBK_CHANGED_DURING_READ"));
    }
    let db = sqlite::Database::open(bytes)?;
    let mut rows = BTreeMap::<String, (String, Vec<u8>)>::new();
    for row in db
        .table("fragments")?
        .ok_or_else(|| err("NBK_NO_FRAGMENTS"))?
    {
        if row.len() != 3 {
            return Err(err("NBK_FRAGMENT_SCHEMA"));
        }
        let [Cell::Text(id), Cell::Text(typ), Cell::Blob(payload)]: [Cell; 3] =
            row.try_into().map_err(|_| err("NBK_FRAGMENT_SCHEMA"))?
        else {
            return Err(err("NBK_FRAGMENT_SCHEMA"));
        };
        rows.insert(id, (typ, payload));
    }
    for row in db.table("local_delta_fragments")?.unwrap_or_default() {
        if row.len() != 4 {
            return Err(err("NBK_DELTA_SCHEMA"));
        }
        if row[3].int()? != 0 {
            rows.remove(row[0].text()?);
        } else {
            let [Cell::Text(id), Cell::Text(typ), Cell::Blob(payload), Cell::Int(_)]: [Cell; 4] =
                row.try_into().map_err(|_| err("NBK_DELTA_SCHEMA"))?
            else {
                return Err(err("NBK_DELTA_SCHEMA"));
            };
            rows.insert(id, (typ, payload));
        }
    }
    if !diagnostic_only
        && !db
            .table("local_action_fragments")?
            .unwrap_or_default()
            .is_empty()
    {
        return Err(err("NBK_PENDING_ACTIONS"));
    }
    let mut eids = BTreeMap::new();
    for row in db.table("kfxid_translation")?.unwrap_or_default() {
        if row.len() != 2 {
            return Err(err("NBK_EID_SCHEMA"));
        }
        eids.insert(row[0].int()?, row[1].text()?.to_owned());
    }
    drop(db);
    let mut symbols = BTreeMap::new();
    if let Some((_, b)) = rows.get("$ion_symbol_table") {
        let V::Annot(a, v) = ion::parse(b)? else {
            return Err(err("NBK_SYMBOL_TABLE"));
        };
        if a != [3] {
            return Err(err("NBK_SYMBOL_TABLE"));
        }
        let mut offset = 9u64;
        if let Some(im) = v.get(6) {
            for i in im.list()? {
                if req(i, 4)?.text()? != "YJ_symbols" {
                    return Err(err("NBK_UNKNOWN_SYMBOL_IMPORT"));
                }
                offset += u64::try_from(req(i, 8)?.int()?).map_err(|_| err("NBK_SYMBOL_TABLE"))?;
            }
        }
        if let Some(local) = v.get(7) {
            for s in local.list()? {
                offset += 1;
                if let V::Text(n) = s {
                    symbols.insert(offset, n.clone());
                }
            }
        }
    }
    let mut fragments = BTreeMap::new();
    let mut root = None;
    for (id, (typ, b)) in rows {
        // DRMION envelope must never be decoded.
        if b.starts_with(b"\xeaDRMION\xee") {
            return Err(err("PROTECTED_CONTENT"));
        }
        if typ != "blob"
            || !b.starts_with(&[0xe0, 1, 0, 0xea])
            || ["$ion_symbol_table", "max_id", "max_eid_in_sections"].contains(&id.as_str())
            || b.len() == 4
        {
            continue;
        }
        let V::Annot(a, v) = ion::parse(&b)? else {
            return Err(err("NBK_UNANNOTATED_FRAGMENT"));
        };
        let kind = *a.first().ok_or_else(|| err("NBK_FRAGMENT_TYPE"))?;
        if kind == 538 && root.replace((*v).clone()).is_some() {
            return Err(err("NBK_DUPLICATE_ROOT"));
        }
        fragments.insert(id, (kind, *v));
    }
    let root = root.ok_or_else(|| err("NBK_NO_READING_ORDER"))?;
    Ok(Notebook {
        symbols,
        fragments,
        root,
        eids,
    })
}
#[derive(Default)]
struct ContentBudget {
    visits: usize,
    active: BTreeSet<*const V>,
}

struct Notebook {
    eids: BTreeMap<i64, String>,
    symbols: BTreeMap<u64, String>,
    fragments: BTreeMap<String, (u64, V)>,
    root: V,
}
impl Notebook {
    fn key(&self, name: &str) -> Result<u64> {
        self.symbols
            .iter()
            .find_map(|(k, v)| (v == name).then_some(*k))
            .ok_or_else(|| err("NBK_SYMBOL_MISSING"))
    }
    fn optional<'a>(&self, v: &'a V, key: &str) -> Option<&'a V> {
        self.key(key).ok().and_then(|k| v.get(k))
    }
    fn field<'a>(&self, v: &'a V, key: &str) -> Result<&'a V> {
        req(v, self.key(key)?)
    }
    fn reference(&self, v: &V) -> Result<String> {
        match v {
            V::Text(s) => Ok(s.clone()),
            V::Int(n) => self
                .eids
                .get(n)
                .cloned()
                .ok_or_else(|| err("NBK_EID_UNKNOWN")),
            V::Sym(n) => Ok(self
                .symbols
                .get(n)
                .cloned()
                .unwrap_or_else(|| format!("${n}"))),
            V::Annot(a, v) if a == &[598] => self.reference(v),
            _ => Err(err(&format!("NBK_REFERENCE_{}", shape(v)))),
        }
    }
    fn fragment(&self, v: &V, kind: u64) -> Result<&V> {
        let id = self.reference(v)?;
        let (k, v) = self
            .fragments
            .get(&id)
            .ok_or_else(|| err("NBK_FRAGMENT_MISSING"))?;
        if *k != kind {
            return Err(err("NBK_FRAGMENT_TYPE"));
        }
        Ok(v)
    }
    fn page_entries(&self) -> Result<Vec<(String, &V)>> {
        let mut pages = Vec::new();
        let mut seen = BTreeSet::new();
        for order in req(&self.root, 169)?.list()? {
            for id in req(order, 170)?.list()? {
                let section = self.fragment(id, 260)?;
                if self.optional(section, "nmdl.template_type").is_some() {
                    continue;
                }
                let page_id = self.reference(id)?;
                if !seen.insert(page_id.clone()) {
                    return Err(err("NBK_DUPLICATE_PAGE"));
                }
                self.field(section, "nmdl.canvas_width")?;
                self.field(section, "nmdl.canvas_height")?;
                pages.push((page_id, section));
            }
        }
        if pages.is_empty() {
            return Err(err("NO_PAGES"));
        }
        Ok(pages)
    }
    fn pages(&self) -> Result<Vec<&V>> {
        Ok(self
            .page_entries()?
            .into_iter()
            .map(|(_, page)| page)
            .collect())
    }
    fn render(&self, page: &V) -> Result<(f64, f64, String, bool)> {
        self.render_layer(page, false)
    }
    fn render_layer(&self, page: &V, overlay: bool) -> Result<(f64, f64, String, bool)> {
        let w = self.field(page, "nmdl.canvas_width")?.num()?;
        let h = self.field(page, "nmdl.canvas_height")?.num()?;
        if !(1.0..=1000000.0).contains(&w) || !(1.0..=1000000.0).contains(&h) {
            return Err(err("NBK_PAGE_DIMENSIONS"));
        }
        if let Some(ppi) = self.optional(page, "nmdl.normalized_ppi") {
            if ppi.num()? != 2520.0 {
                return Err(err("NBK_PAGE_PPI"));
            }
        }
        if let Some(template) = self
            .optional(page, "nmdl.template_id")
            .or_else(|| self.optional(&self.root, "nmdl.template_id"))
        {
            let id = self
                .reference(template)
                .map_err(|e| err(&format!("TEMPLATE_ID_{e}")))?;
            if id != "$349" {
                let template = self.fragment(template, 260)?;
                let name = self
                    .reference(self.field(template, "nmdl.template_type")?)
                    .map_err(|e| err(&format!("TEMPLATE_TYPE_{e}")))?
                    .to_ascii_lowercase();
                if !name.contains("blank") {
                    return Err(err("NBK_UNSUPPORTED_TEMPLATE"));
                }
            }
        }
        let contents = req(page, 141)?.list()?;
        if contents.len() != 1 {
            return Err(err("NBK_PAGE_LAYOUT"));
        }
        let mut pdf = String::new();
        let mut damaged = false;
        self.content(
            &contents[0],
            &mut pdf,
            &mut damaged,
            overlay,
            0,
            &mut ContentBudget::default(),
        )?;
        Ok((w, h, pdf, damaged))
    }
    fn content(
        &self,
        v: &V,
        out: &mut String,
        damaged: &mut bool,
        overlay: bool,
        depth: usize,
        budget: &mut ContentBudget,
    ) -> Result<()> {
        budget.visits += 1;
        if budget.visits > 100_000 {
            return Err(err("NBK_CONTENT_LIMIT"));
        }
        if depth > 96 {
            return Err(err("NBK_CONTENT_DEPTH"));
        }
        if let V::Annot(ids, value) = v {
            if ids == &[608] {
                return self.content(value, out, damaged, overlay, depth + 1, budget);
            }
        }
        if matches!(v, V::Sym(_) | V::Text(_) | V::Annot(_, _)) {
            let fragment = self.fragment(v, 608)?;
            let key = std::ptr::from_ref(fragment);
            if !budget.active.insert(key) {
                return Err(err("NBK_CONTENT_CYCLE"));
            }
            let result = self.content(fragment, out, damaged, overlay, depth + 1, budget);
            budget.active.remove(&key);
            return result;
        }
        let V::Struct(_) = v else {
            return Err(err("NBK_CONTENT"));
        };
        if overlay && matches!(req(v, 159)?, V::Sym(272)) {
            // Annotation canvases may contain an original-page image layer.
            // The original PDF already supplies it. Only the explicit image
            // layer shape is allowed here; notebook export still requires it.
            if let V::Struct(fields) = v {
                if fields
                    .keys()
                    .all(|k| [56, 57, 58, 59, 66, 67, 159, 183, 250, 598].contains(k))
                    && fields.contains_key(&250)
                {
                    return Ok(());
                }
            }
            return Err(err("NBK_ANNOTATION_IMAGE_LAYOUT"));
        }
        if !matches!(req(v, 159)?, V::Sym(270)) {
            let code = match req(v, 159)? {
                V::Sym(id) => format!("symbol_{id}"),
                other => shape(other),
            };
            return Err(err(&format!("NBK_CONTENT_TYPE_{code}_{}", shape(v))));
        }
        if let Some(list) = v.get(146) {
            for c in list.list()? {
                self.content(c, out, damaged, overlay, depth + 1, budget)?
            }
        }
        if let Some(story) = v.get(176) {
            let story = self.fragment(story, 259)?;
            let key = std::ptr::from_ref(story);
            if !budget.active.insert(key) {
                return Err(err("NBK_CONTENT_CYCLE"));
            }
            for c in req(story, 146)?.list()? {
                self.content(c, out, damaged, overlay, depth + 1, budget)?
            }
            budget.active.remove(&key);
        }
        if let Some(kind) = self.optional(v, "nmdl.type") {
            match self.reference(kind)?.as_str() {
                "nmdl.stroke_group" => {
                    if let Some(flag) = self.optional(v, "nmdl.chunked") {
                        if !matches!(flag, V::Bool(true)) {
                            return Err(err("NBK_STROKE_GROUP"));
                        }
                    }
                }
                "nmdl.stroke" => {
                    // Roll back any operators belonging to the failed stroke.
                    // Other strokes and the original page order remain intact.
                    let start = out.len();
                    if self.stroke(v, out).is_err() {
                        out.truncate(start);
                        *damaged = true;
                    }
                }
                _ => return Err(err("NBK_STROKE_TYPE")),
            }
        }
        if let Some(layout) = v.get(156) {
            if !matches!(layout, V::Sym(323)) {
                return Err(err("NBK_CONTENT_LAYOUT"));
            }
        }
        if v.get(146).is_none() && v.get(176).is_none() && self.optional(v, "nmdl.type").is_none() {
            return Err(err("NBK_EMPTY_CONTENT_UNRECOGNIZED"));
        }
        Ok(())
    }
    fn stroke(&self, v: &V, out: &mut String) -> Result<()> {
        let brush = self.field(v, "nmdl.brush_type")?.int()?;
        if ![0, 1, 5, 6, 7].contains(&brush) {
            return Err(err("NBK_BRUSH_UNSUPPORTED"));
        }
        let color = self.field(v, "nmdl.color")?.int()?;
        if !(0..=0xffffff).contains(&color) {
            return Err(err("NBK_STROKE_COLOR"));
        }
        let thickness = self.field(v, "nmdl.thickness")?.num()?;
        if !(0.01..=10000.0).contains(&thickness) {
            return Err(err("NBK_STROKE_THICKNESS"));
        }
        let bounds = self.field(v, "nmdl.stroke_bounds")?.list()?;
        if bounds.len() != 4 {
            return Err(err("NBK_STROKE_BOUNDS"));
        }
        let points = self.field(v, "nmdl.stroke_points")?;
        let count = usize::try_from(self.field(points, "nmdl.num_points")?.int()?)
            .map_err(|_| err("NBK_STROKE_COUNT"))?;
        if count == 0 || count > 1_000_000 {
            return Err(err("NBK_STROKE_COUNT"));
        }
        let xs = decode(self.field(points, "nmdl.position_x")?.blob()?, count)?;
        let ys = decode(self.field(points, "nmdl.position_y")?.blob()?, count)?;
        let width = self
            .optional(points, "nmdl.thickness_adjust_factor")
            .map(|v| decode(v.blob()?, count))
            .transpose()?
            .unwrap_or_else(|| vec![100; count]);
        let density = self
            .optional(points, "nmdl.density_adjust_factor")
            .map(|v| decode(v.blob()?, count))
            .transpose()?
            .unwrap_or_else(|| vec![100; count]);
        let bounds = [
            bounds[0].num()?,
            bounds[1].num()?,
            bounds[2].num()?,
            bounds[3].num()?,
        ];
        let [left, top, right, bottom] = bounds;
        if !bounds.iter().all(|v| v.is_finite()) || right < left || bottom < top {
            return Err(err("NBK_STROKE_BOUNDS"));
        }
        for i in 0..count {
            let x = left + xs[i] as f64;
            let y = top + ys[i] as f64;
            if x < left
                || x > right
                || y < top
                || y > bottom
                || !(0..=1000).contains(&width[i])
                || !(0..=300).contains(&density[i])
            {
                return Err(err("NBK_STROKE_RANGE"));
            }
        }
        writeln!(out, "q")?;
        if brush == 1 {
            writeln!(out, "/Highlight gs")?
        }
        // Emit a constant-width/constant-density stroke as one connected path.
        // In particular, highlighter opacity is applied once across all joins.
        if count > 1
            && width.iter().all(|n| *n == width[0])
            && density.iter().all(|n| *n == density[0])
        {
            let d = (density[0] as f64 / 100.0).min(1.0);
            let rgb = [16, 8, 0].map(|s| 1.0 - (1.0 - ((color >> s) & 255) as f64 / 255.0) * d);
            let stroke_width = thickness * (width[0] as f64 / 100.0);
            if stroke_width > 0.0 {
                writeln!(
                    out,
                    "{:.6} {:.6} {:.6} RG {:.6} w {:.4} {:.4} m",
                    rgb[0],
                    rgb[1],
                    rgb[2],
                    stroke_width,
                    left + xs[0] as f64,
                    top + ys[0] as f64
                )?;
                for i in 1..count {
                    writeln!(
                        out,
                        "{:.4} {:.4} l",
                        left + xs[i] as f64,
                        top + ys[i] as f64
                    )?;
                }
                writeln!(out, "S")?;
            }
            writeln!(out, "Q")?;
            return Ok(());
        }
        for i in 0..count {
            if count > 1 && i == 0 {
                continue;
            }
            let j = i.saturating_sub(1);
            let d = (density[i] as f64 / 100.0).min(1.0);
            let rgb = [16, 8, 0].map(|s| 1.0 - (1.0 - ((color >> s) & 255) as f64 / 255.0) * d);
            let width = thickness * (width[i] as f64 / 100.0);
            if width == 0.0 {
                continue;
            }
            writeln!(
                out,
                "{:.6} {:.6} {:.6} RG {:.6} w {:.4} {:.4} m {:.4} {:.4} l S",
                rgb[0],
                rgb[1],
                rgb[2],
                width,
                left + xs[j] as f64,
                top + ys[j] as f64,
                left + xs[i] as f64 + if count == 1 { 0.001 } else { 0.0 },
                top + ys[i] as f64
            )?;
        }
        writeln!(out, "Q")?;
        Ok(())
    }
}
fn decode(data: &[u8], count: usize) -> Result<Vec<i64>> {
    if data.len() < 6
        || data[..2] != [1, 1]
        || u32::from_le_bytes(data[2..6].try_into().unwrap()) as usize != count
    {
        return Err(err("NBK_STROKE_ENCODING"));
    }
    let mut payload = &data[6..];
    let nibs = ion::take(&mut payload, count.div_ceil(2))?;
    if count % 2 != 0 && nibs.last().unwrap() & 15 != 0 {
        return Err(err("NBK_STROKE_PADDING"));
    }
    let mut result = Vec::with_capacity(count);
    let mut velocity = 0i64;
    let mut value = 0i64;
    for i in 0..count {
        let inst = if i % 2 == 0 {
            nibs[i / 2] >> 4
        } else {
            nibs[i / 2] & 15
        };
        let n = (inst & 3) as usize;
        let mut delta = if inst & 4 != 0 {
            n as i64
        } else {
            ion::take(&mut payload, n)?
                .iter()
                .enumerate()
                .fold(0i64, |a, (i, b)| a | (*b as i64) << (i * 8))
        };
        if inst & 8 != 0 {
            delta = -delta
        }
        if i == 0 {
            value = delta
        } else {
            velocity = velocity
                .checked_add(delta)
                .ok_or_else(|| err("NBK_STROKE_OVERFLOW"))?;
            value = value
                .checked_add(velocity)
                .ok_or_else(|| err("NBK_STROKE_OVERFLOW"))?
        }
        result.push(value);
    }
    if !payload.is_empty() {
        return Err(err("NBK_STROKE_TRAILING"));
    }
    Ok(result)
}
struct PageChoice {
    total: usize,
    indices: Vec<usize>,
    preview: bool,
}

impl PageChoice {
    fn parse(args: &[std::ffi::OsString]) -> Result<Option<Self>> {
        if args.is_empty() {
            return Ok(None);
        }
        let [option, count, value] = args else {
            return Err(err("USAGE"));
        };
        let total = count
            .to_str()
            .ok_or_else(|| err("USAGE"))?
            .parse::<usize>()?;
        let value = value.to_str().ok_or_else(|| err("USAGE"))?;
        let preview = option == "--preview";
        let indices = if preview {
            let first = value.parse::<usize>()?;
            if !(1..=total).contains(&first) || total > 100_000 {
                return Err(err("PAGE_RANGE"));
            }
            (first - 1..(first - 1 + selection::TILES).min(total)).collect()
        } else if option == "--pages" {
            selection::decode_pages(total, value).ok_or_else(|| err("PAGE_RANGE"))?
        } else {
            return Err(err("USAGE"));
        };
        Ok(Some(Self {
            total,
            indices,
            preview,
        }))
    }
}

fn original_pdf(source: &[u8]) -> Result<&[u8]> {
    if source.starts_with(b"%PDF-") {
        Ok(source)
    } else {
        kfx::original_pdf(source)
    }
}

fn fixed(
    source: &Path,
    notes: Option<(&Path, &Path)>,
    output: &Path,
    choice: Option<PageChoice>,
) -> Result<()> {
    if output.exists() {
        return Err(err("OUTPUT_EXISTS"));
    }
    let source = read_input(source)?;
    let original = original_pdf(&source)?;
    let mut ink = BTreeMap::<usize, Vec<pdf_overlay::Canvas>>::new();
    let mut damaged_pages = BTreeSet::new();
    let mut unlocated = 0usize;
    let mut ranges = None;
    if let Some((nbk, mapping)) = notes {
        let notebook = read_nbk(nbk, false)?;
        let pages = notebook.page_entries()?;
        let map = String::from_utf8(read_input(mapping)?)?;
        let mut references = BTreeMap::<String, usize>::new();
        for line in map.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let parts = line.split('\t').collect::<Vec<_>>();
            if parts.len() != 3 || parts[2].is_empty() {
                return Err(err("ANNOTATION_MAPPING_FORMAT"));
            }
            let position = parts[1]
                .parse::<u64>()
                .map_err(|_| err("ANNOTATION_MAPPING_FORMAT"))?;
            let page = match parts[0] {
                "page" => usize::try_from(
                    position
                        .checked_sub(1)
                        .ok_or_else(|| err("ANNOTATION_MAPPING_RANGE"))?,
                )
                .map_err(|_| err("ANNOTATION_MAPPING_RANGE"))?,
                "pid" => {
                    if ranges.is_none() {
                        ranges = Some(kfx::page_ranges(&source)?);
                    }
                    ranges
                        .as_ref()
                        .unwrap()
                        .iter()
                        .position(|r| r.start <= position && position < r.end)
                        .ok_or_else(|| err("ANNOTATION_UNLOCATED_POSITION"))?
                }
                _ => return Err(err("ANNOTATION_MAPPING_FORMAT")),
            };
            if references.insert(parts[2].to_string(), page).is_some() {
                return Err(err("ANNOTATION_DUPLICATE_MAPPING"));
            }
        }
        for (id, page) in pages {
            if let Some(index) = references.remove(&id) {
                let output_index = if let Some(pick) = &choice {
                    if index >= pick.total {
                        return Err(err("PDF_ANNOTATION_PAGE_RANGE"));
                    }
                    let Ok(pos) = pick.indices.binary_search(&index) else {
                        continue;
                    };
                    pos
                } else {
                    index
                };
                let (w, h, content, damaged) = notebook.render_layer(page, true)?;
                if damaged {
                    damaged_pages.insert(output_index + 1);
                }
                if !content.trim().is_empty() {
                    ink.entry(index).or_default().push(pdf_overlay::Canvas {
                        width: w,
                        height: h,
                        operators: content,
                    });
                }
            } else {
                let (_, _, content, damaged) = notebook.render_layer(page, true)?;
                if damaged || !content.trim().is_empty() {
                    unlocated += 1;
                }
            }
        }
        if !references.is_empty() {
            return Err(err("ANNOTATION_UNKNOWN_CANVAS"));
        }
    }
    let mut tmp = output.as_os_str().to_owned();
    tmp.push(format!(".{}.partial", std::process::id()));
    let temp = PathBuf::from(tmp);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| -> Result<usize> {
        let count = pdf_overlay::overlay(
            original,
            &ink,
            ranges.as_ref().map(|v| v.len()),
            choice.as_ref(),
            &mut file,
        )?;
        file.sync_all()?;
        drop(file);
        publish(&temp, output, choice.as_ref())?;
        Ok(count)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    let page_count = result?;
    let damaged: Vec<_> = damaged_pages.into_iter().collect();
    println!(
        "{{\"pages\":{page_count},\"damaged\":{:?},\"unlocated\":{unlocated}}}",
        damaged
    );
    Ok(())
}
fn publish(temp: &Path, output: &Path, choice: Option<&PageChoice>) -> Result<()> {
    if let Some(pick) = choice.filter(|p| p.preview) {
        preview::render(temp, pick.indices.len())?;
        fs::remove_file(temp)?;
    } else {
        fs::rename(temp, output)?;
    }
    Ok(())
}
fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    let input = PathBuf::from(args.get(2).ok_or_else(|| err("USAGE"))?);
    let cmd = args
        .get(1)
        .and_then(|a| a.to_str())
        .ok_or_else(|| err("USAGE"))?;
    if cmd == "book" || cmd == "summary" {
        if args.len() != 6 {
            return Err(err("USAGE"));
        }
        let source = read_input(&input)?;
        let notebook = read_nbk(Path::new(&args[3]), false)?;
        let mapping = String::from_utf8(read_input(&args[4])?)?;
        let output = PathBuf::from(&args[5]);
        if output.exists() {
            return Err(err("OUTPUT_EXISTS"));
        }
        let mut tmp = output.as_os_str().to_owned();
        tmp.push(format!(".{}.partial", std::process::id()));
        let temporary = PathBuf::from(tmp);
        if temporary.exists() {
            return Err(err("OUTPUT_EXISTS"));
        }
        let result = (|| -> Result<reflow::Report> {
            let report =
                reflow::export(&source, &notebook, &mapping, &temporary, cmd == "summary")?;
            fs::rename(&temporary, &output)?;
            Ok(report)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        let report = result?;
        println!(
            "{{\"pages\":{},\"damaged\":{:?},\"unlocated\":{}}}",
            report.pages, report.damaged, report.unlocated
        );
        return Ok(());
    }
    if cmd == "inspect-pdf" {
        if args.len() != 3 {
            return Err(err("USAGE"));
        }
        let bytes = read_input(&input)?;
        let count = pdf_overlay::page_count(original_pdf(&bytes)?)?;
        println!("{{\"pages\":{count}}}");
        return Ok(());
    }
    if cmd == "pdf" || cmd == "annotated" {
        let output = if cmd == "pdf" { 3 } else { 5 };
        if args.len() <= output {
            return Err(err("USAGE"));
        }
        return fixed(
            &input,
            (cmd == "annotated").then(|| (Path::new(&args[3]), Path::new(&args[4]))),
            Path::new(&args[output]),
            PageChoice::parse(&args[output + 1..])?,
        );
    }
    if cmd == "diagnose-layout" {
        if args.len() != 3 {
            return Err(err("USAGE"));
        }
        let notebook = read_nbk(&input, true)?;
        let mut stats = Vec::new();
        for order in req(&notebook.root, 169)?.list()? {
            let mut pages = 0usize;
            let mut templates = 0usize;
            let mut refs = BTreeMap::<String, usize>::new();
            for id in req(order, 170)?.list()? {
                let section = notebook.fragment(id, 260)?;
                let typ = notebook.optional(section, "nmdl.template_type");
                if let Some(typ) = typ {
                    templates += 1;
                    *refs.entry(format!("template_{}", shape(typ))).or_default() += 1;
                } else {
                    pages += 1;
                    let info = notebook
                        .optional(section, "nmdl.template_id")
                        .or_else(|| notebook.optional(&notebook.root, "nmdl.template_id"));
                    let t = info.map(shape).unwrap_or_else(|| "none".into());
                    *refs.entry(format!("page_template_{t}")).or_default() += 1;
                    let layouts = req(section, 141)?.list()?;
                    for layout in layouts {
                        *refs
                            .entry(format!("page_layout_{}", shape(layout)))
                            .or_default() += 1;
                    }
                }
            }
            let fields = refs
                .iter()
                .map(|(s, c)| format!("\"{s}\":{c}"))
                .collect::<Vec<_>>()
                .join(",");
            stats.push(format!(
                "{{\"pages\":{pages},\"templates\":{templates},\"fields\":{{{fields}}}}}"
            ));
        }
        println!("{{\"orders\":[{}]}}", stats.join(","));
        return Ok(());
    }
    if cmd == "diagnose-render" || cmd == "diagnose-overlay" {
        if args.len() != 3 {
            return Err(err("USAGE"));
        }
        let notebook = read_nbk(&input, true)?;
        let pages = notebook.pages()?;
        let mut result = BTreeMap::<String, Vec<usize>>::new();
        for (i, p) in pages.iter().enumerate() {
            match notebook.render_layer(p, cmd == "diagnose-overlay") {
                Ok((_, _, content, damaged)) => result
                    .entry(if damaged {
                        "damaged".into()
                    } else if content.trim().is_empty() {
                        "empty".into()
                    } else {
                        "ok".into()
                    })
                    .or_default()
                    .push(i + 1),
                Err(e) => result.entry(e.to_string()).or_default().push(i + 1),
            }
        }
        let status = result
            .iter()
            .map(|(s, p)| format!("\"{s}\":{:?}", p))
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "{{\"pages\":{},\"render_status\":{{{status}}}}}",
            pages.len()
        );
        return Ok(());
    }
    if cmd == "diagnose" {
        if args.len() != 3 {
            return Err(err("USAGE"));
        }
        return diagnose(&input);
    }
    if cmd == "inspect-position-map" {
        if args.len() != 3 {
            return Err(err("USAGE"));
        }
        let bytes = read_input(&input)?;
        let ranges = kfx::page_ranges(&bytes)?;
        let contiguous = ranges.windows(2).all(|r| r[0].end == r[1].start);
        println!("{{\"pages\":{},\"contiguous\":{contiguous}}}", ranges.len());
        return Ok(());
    }
    if cmd == "inspect-book" {
        if args.len() != 3 {
            return Err(err("USAGE"));
        }
        let bytes = read_input(&input)?;
        let book = kfx::reflow_book(&bytes)?;
        let entities = kfx::entities(&bytes)?;
        let symbols = kfx::symbols(&bytes)?;
        let mut formats = BTreeMap::<String, usize>::new();
        for image in &book.images {
            let format = match kfx::raw_image(&entities, &symbols, image.resource_id) {
                Ok(raw) if raw.starts_with(b"\xff\xd8") => "jpeg".into(),
                Ok(raw) if raw.starts_with(b"\x89PNG") => "png".into(),
                Ok(raw) if raw.starts_with(b"II\xbc\x01") => "jxr".into(),
                Ok(_) => "unknown".into(),
                Err(e) => e.to_string(),
            };
            *formats.entry(format).or_default() += 1;
        }
        let image_ordered = book
            .images
            .windows(2)
            .all(|r| r[0].pid <= r[1].pid && r[0].section <= r[1].section);
        let text_chars: usize = book
            .spans
            .iter()
            .map(|span| span.text.chars().count())
            .sum();
        let contiguous = book
            .spans
            .windows(2)
            .all(|s| s[0].end <= s[1].start && s[0].section <= s[1].section);
        println!("{{\"sections\":{},\"text_spans\":{},\"text_chars\":{text_chars},\"images\":{},\"image_formats\":{:?},\"ordered\":{contiguous},\"images_ordered\":{image_ordered}}}",book.sections,book.spans.len(),book.image_count,formats);
        return Ok(());
    }
    if cmd == "inspect-kfx" {
        if args.len() != 3 {
            return Err(err("USAGE"));
        }
        let bytes = read_input(&input)?;
        let entities = kfx::entities(&bytes)?;
        let pdf_count = entities
            .iter()
            .filter(|e| e.kind == 417 && e.payload.starts_with(b"%PDF-"))
            .count();
        println!(
            "{{\"entities\":{},\"pdf_resources\":{pdf_count}}}",
            entities.len()
        );
        return Ok(());
    }
    if cmd == "original-pdf" {
        if args.len() != 4 {
            return Err(err("USAGE"));
        }
        let bytes = read_input(&input)?;
        let pdf = kfx::original_pdf(&bytes)?;
        let output = PathBuf::from(&args[3]);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&output)?;
        use std::io::Write;
        if let Err(e) = file.write_all(pdf).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(output);
            return Err(e.into());
        }
        println!("{{\"bytes\":{}}}", pdf.len());
        return Ok(());
    }
    if cmd != "notebook" && cmd != "inspect" {
        return Err(err("UNSUPPORTED_EXPORT_MODE"));
    }
    if (cmd == "inspect" && args.len() != 3) || (cmd == "notebook" && args.len() < 4) {
        return Err(err("USAGE"));
    }
    let notebook = read_nbk(&input, false)?;
    let pages = notebook.pages()?;
    if cmd == "inspect" {
        let trailing_blank = pages.last().is_some_and(|p| {
            notebook
                .render(p)
                .is_ok_and(|(_, _, content, damaged)| !damaged && content.trim().is_empty())
        });
        println!(
            "{{\"pages\":{},\"trailing_blank\":{trailing_blank}}}",
            pages.len()
        );
        return Ok(());
    }
    let choice = PageChoice::parse(&args[4..])?;
    if choice
        .as_ref()
        .is_some_and(|pick| pick.total != pages.len())
    {
        return Err(err("NBK_PAGE_COUNT_MISMATCH"));
    }
    let output = PathBuf::from(&args[3]);
    if output.exists() {
        return Err(err("OUTPUT_EXISTS"));
    }
    let mut tmp = output.as_os_str().to_owned();
    tmp.push(format!(".{}.partial", std::process::id()));
    let temp = PathBuf::from(tmp);
    if temp.exists() {
        return Err(err("OUTPUT_EXISTS"));
    }
    let mut damaged_pages = Vec::new();
    let conversion = (|| -> Result<()> {
        let mut pdf = pdf::Pdf::new(&temp)?;
        let mut count = 0;
        for (i, p) in pages.iter().enumerate() {
            if choice
                .as_ref()
                .is_some_and(|pick| pick.indices.binary_search(&i).is_err())
            {
                continue;
            }
            count += 1;
            let (w, h, content, damaged) = notebook
                .render(p)
                .map_err(|e| err(&format!("PAGE_{}:{e}", i + 1)))?;
            if damaged {
                damaged_pages.push(count);
            }
            pdf.page(w, h, &content)?;
        }
        pdf.finish()?;
        publish(&temp, &output, choice.as_ref())
    })();
    if conversion.is_err() {
        let _ = fs::remove_file(&temp);
    }
    conversion?;
    println!(
        "{{\"pages\":{},\"damaged\":{:?},\"unlocated\":0}}",
        choice
            .as_ref()
            .map_or(pages.len(), |pick| pick.indices.len()),
        damaged_pages
    );
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("ERROR:{e}");
        std::process::exit(1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_delta() {
        assert_eq!(
            decode(&[1, 1, 3, 0, 0, 0, 0x65, 0x00], 3).unwrap(),
            vec![2, 3, 4]
        );
    }
    #[test]
    fn truncated_stroke() {
        assert!(decode(&[1, 1, 3, 0, 0, 0, 0x31], 3).is_err())
    }
}
