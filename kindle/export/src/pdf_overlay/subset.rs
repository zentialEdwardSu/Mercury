//! A partial export starts a fresh PDF. An incremental update would leave
//! the omitted pages and the entire original cross-reference chain in it.
use super::*;

type Id = (u32, u16);

fn number(value: f64) -> Value {
    Value::Scalar(value.to_string().into_bytes())
}

struct CopyMap {
    excluded: BTreeSet<Id>,
    ids: BTreeMap<Id, u32>,
    pending: Vec<Id>,
}
impl CopyMap {
    fn references(&mut self, value: &mut Value) {
        match value {
            Value::Ref(id, generation) => {
                let key = (*id, *generation);
                if self.excluded.contains(&key) {
                    // A link destination can point to a page outside the excerpt.
                    *value = Value::Scalar(b"null".to_vec());
                } else {
                    let next = self.ids.len() as u32 + 1;
                    *id = *self.ids.entry(key).or_insert_with(|| {
                        self.pending.push(key);
                        next
                    });
                    *generation = 0;
                }
            }
            Value::Dict(fields) => {
                for child in fields.values_mut() {
                    self.references(child);
                }
            }
            Value::Array(items) => {
                for child in items {
                    self.references(child);
                }
            }
            Value::Scalar(_) => {}
        }
    }
}

pub(super) fn write_tree(
    doc: &Document<'_>,
    pages: &mut [Page],
    indices: &[usize],
    output: &mut (impl Write + Seek),
    offsets: &mut BTreeMap<u32, (usize, u16)>,
) -> Result<u32> {
    let root = get(&doc.trailer, b"/Root")?.reference()?;
    let tree = get(doc.object(root.0, root.1)?.dict()?, b"/Pages")?.reference()?;
    output.write_all(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")?;
    object(
        output,
        offsets,
        (1, 0),
        b"<< /Type /Catalog /Pages 2 0 R >>",
    )?;
    let mut kids = format!("<< /Type /Pages /Count {} /Kids [", indices.len()).into_bytes();
    let mut copied = CopyMap {
        excluded: pages.iter().map(|p| p.id).collect(),
        ids: BTreeMap::from([(root, 1), (tree, 2)]),
        pending: Vec::new(),
    };
    for (pos, &i) in indices.iter().enumerate() {
        let id = pages[i].id;
        copied.excluded.remove(&id);
        copied.ids.insert(id, pos as u32 + 3);
        write!(kids, "{} 0 R ", pos + 3)?;
    }
    kids.extend_from_slice(b"] >>");
    object(output, offsets, (2, 0), &kids)?;

    for &i in indices {
        let page = &mut pages[i];
        page.id = (copied.ids[&page.id], 0);
        let d = &mut page.dictionary;
        // Materialize the four inheritable attributes before reparenting.
        d.retain(|key, _| {
            matches!(
                key.as_slice(),
                b"/Type"
                    | b"/Resources"
                    | b"/Contents"
                    | b"/Annots"
                    | b"/Group"
                    | b"/UserUnit"
                    | b"/BleedBox"
                    | b"/TrimBox"
                    | b"/ArtBox"
            )
        });
        d.insert(b"/Parent".to_vec(), Value::Ref(tree.0, tree.1));
        d.insert(
            b"/MediaBox".to_vec(),
            Value::Array(page.media.map(number).into()),
        );
        d.insert(
            b"/CropBox".to_vec(),
            Value::Array(page.bounds.map(number).into()),
        );
        d.insert(b"/Rotate".to_vec(), number(page.rotation as f64));
        if !d.contains_key(b"/Resources".as_slice()) {
            if let Some((id, generation)) = page.resources {
                let parent = doc.object(id, generation)?;
                d.insert(
                    b"/Resources".to_vec(),
                    get(parent.dict()?, b"/Resources")?.clone(),
                );
            }
        }
        // Normalize indirect arrays here so the later ink append uses the
        // same sanitized annotations as the resource traversal.
        if let Some(annots) = d.get_mut(b"/Annots".as_slice()) {
            *annots = doc.resolve(annots)?;
        }
        for v in d.values_mut() {
            copied.references(v);
        }
    }
    // Copy each reachable resource once. Never copy whole object streams,
    // which can contain dictionaries belonging to unrelated pages.
    while let Some(id) = copied.pending.pop() {
        let (mut value, stream) = doc.read_object(id.0, id.1, true)?;
        if let Value::Dict(d) = &value {
            let kind = d.get(b"/Type".as_slice()).and_then(|v| v.bytes().ok());
            if matches!(
                kind,
                Some(b"/Pages" | b"/Page" | b"/Catalog" | b"/ObjStm" | b"/XRef")
            ) {
                return Err(err("PDF_UNEXPECTED_PAGE_REFERENCE"));
            }
        }
        copied.references(&mut value);
        let mut data = Vec::new();
        value.write(&mut data)?;
        if let Some(stream) = stream {
            data.extend_from_slice(b"\nstream\n");
            data.extend_from_slice(stream);
            data.extend_from_slice(b"\nendstream");
        }
        object(output, offsets, (copied.ids[&id], 0), &data)?;
    }
    Ok(copied.ids.len() as u32 + 1)
}
