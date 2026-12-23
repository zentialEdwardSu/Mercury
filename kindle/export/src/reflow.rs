use crate::{err, kfx, pdf, raster, Notebook, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Circle,
    Underline,
    Highlight,
    Canvas,
}
struct Mark {
    kind: Kind,
    start: u64,
    end: u64,
    note: Option<String>,
    located: bool,
}
pub struct Report {
    pub pages: usize,
    pub damaged: Vec<usize>,
    pub unlocated: usize,
}
fn marks(tsv: &str) -> Result<Vec<Mark>> {
    let mut marks = Vec::new();
    let mut previous = 0u64;
    for line in tsv.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts = line.split('\t').collect::<Vec<_>>();
        if parts.len() != 4 {
            return Err(err("BOOK_ANNOTATION_MAPPING_FORMAT"));
        }
        let kind = match parts[0] {
            "CIRCLE" => Kind::Circle,
            "UNDERLINE" => Kind::Underline,
            "HIGHLIGHT" => Kind::Highlight,
            "HANDWRITTENINLINENOTE" => Kind::Canvas,
            _ => return Err(err("BOOK_ANNOTATION_MAPPING_FORMAT")),
        };
        let start = parts[1]
            .parse::<u64>()
            .map_err(|_| err("BOOK_ANNOTATION_RANGE"))?;
        let raw_end = parts[2]
            .parse::<u64>()
            .map_err(|_| err("BOOK_ANNOTATION_RANGE"))?;
        if start < previous || raw_end < start {
            return Err(err("BOOK_ANNOTATION_RANGE"));
        }
        previous = start;
        let end = if raw_end == start {
            start
                .checked_add(1)
                .ok_or_else(|| err("BOOK_ANNOTATION_RANGE"))?
        } else {
            raw_end
        };
        let note = if kind == Kind::Canvas {
            if parts[3].is_empty() || parts[3] == "-" {
                return Err(err("BOOK_ANNOTATION_MAPPING_FORMAT"));
            }
            Some(parts[3].to_string())
        } else {
            if parts[3] != "-" {
                return Err(err("BOOK_ANNOTATION_MAPPING_FORMAT"));
            }
            None
        };
        marks.push(Mark {
            kind,
            start,
            end,
            note,
            located: false,
        });
    }
    Ok(marks)
}

const WIDTH: f64 = 446.4;
const HEIGHT: f64 = 595.2;
const MARGIN: f64 = 30.0;
const FONT: f64 = 12.0;
const LINE: f64 = 17.0;
struct Glyph {
    ch: char,
    x: f64,
    width: f64,
    highlight: bool,
    underline: bool,
    circle: bool,
}
struct Layout {
    pdf: pdf::Pdf,
    pages: usize,
    damaged: Vec<usize>,
    page_damaged: bool,
    current: String,
    images: Vec<usize>,
    line: Vec<Glyph>,
    x: f64,
    y: f64,
}
impl Layout {
    fn new(path: &Path) -> Result<Self> {
        Ok(Self {
            pdf: pdf::Pdf::new(path)?,
            pages: 0,
            damaged: Vec::new(),
            page_damaged: false,
            current: String::new(),
            images: Vec::new(),
            line: Vec::new(),
            x: MARGIN,
            y: HEIGHT - MARGIN - FONT,
        })
    }
    fn page(&mut self) -> Result<()> {
        self.line()?;
        if !self.current.trim().is_empty() || self.page_damaged {
            self.pdf
                .text_page(WIDTH, HEIGHT, &self.current, &self.images)?;
            self.pages += 1;
            if self.page_damaged {
                self.damaged.push(self.pages)
            }
        }
        self.current.clear();
        self.images.clear();
        self.page_damaged = false;
        self.x = MARGIN;
        self.y = HEIGHT - MARGIN - FONT;
        Ok(())
    }
    fn reserve(&mut self, height: f64) -> Result<()> {
        if self.y - height < MARGIN {
            self.page()?;
        }
        Ok(())
    }
    fn line(&mut self) -> Result<()> {
        if self.line.is_empty() {
            return Ok(());
        }
        let y = self.y;
        let line = std::mem::take(&mut self.line);
        // Background highlight is drawn before the glyphs.
        for glyph in &line {
            if glyph.highlight {
                writeln!(
                    self.current,
                    "q 1 0.9 0.35 rg {:.3} {:.3} {:.3} {:.3} re f Q",
                    glyph.x,
                    y - 2.0,
                    glyph.width,
                    FONT + 4.0
                )?;
            }
        }
        for glyph in &line {
            if glyph.ch.is_control() {
                continue;
            }
            if glyph.ch as u32 > 0xffff {
                return Err(err("KFX_SUPPLEMENTARY_TEXT_UNSUPPORTED"));
            }
            writeln!(
                self.current,
                "BT /F {FONT:.2} Tf 0 g 1 0 0 1 {:.3} {:.3} Tm <{:04X}> Tj ET",
                glyph.x, y, glyph.ch as u32
            )?;
            if glyph.underline {
                writeln!(
                    self.current,
                    "q 0 G 0.7 w {:.3} {:.3} m {:.3} {:.3} l S Q",
                    glyph.x,
                    y - 1.7,
                    glyph.x + glyph.width,
                    y - 1.7
                )?;
            }
        }
        // Draw a single oval around each contiguous marked run in this line.
        let mut i = 0usize;
        while i < line.len() {
            if !line[i].circle {
                i += 1;
                continue;
            }
            let start = line[i].x;
            while i + 1 < line.len() && line[i + 1].circle {
                i += 1
            }
            let end = line[i].x + line[i].width;
            let cx = (start + end) / 2.0;
            let rx = (end - start) / 2.0 + 1.5;
            let cy = y + 4.5;
            let ry = 8.0;
            let k = 0.55228475;
            writeln!(self.current,"q 0 G 0.8 w {:.3} {:.3} m {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c S Q",
                cx+rx,cy,cx+rx,cy+k*ry,cx+k*rx,cy+ry,cx,cy+ry,cx-k*rx,cy+ry,cx-rx,cy+k*ry,cx-rx,cy,cx-rx,cy-k*ry,cx-k*rx,cy-ry,cx,cy-ry,cx+k*rx,cy-ry,cx+rx,cy-k*ry,cx+rx,cy)?;
            i += 1;
        }
        self.x = MARGIN;
        self.y -= LINE;
        Ok(())
    }
    fn gap(&mut self) -> Result<()> {
        self.line()?;
        self.y -= LINE / 2.0;
        Ok(())
    }
    fn glyph(&mut self, ch: char, highlight: bool, underline: bool, circle: bool) -> Result<()> {
        if ch == '\n' || ch == '\r' {
            return self.gap();
        }
        let width = if ch.is_ascii() { FONT * 0.55 } else { FONT };
        if self.x + width > WIDTH - MARGIN {
            self.line()?
        }
        self.reserve(FONT + 2.0)?;
        self.line.push(Glyph {
            ch,
            x: self.x,
            width,
            highlight,
            underline,
            circle,
        });
        self.x += width;
        Ok(())
    }
    fn canvas(&mut self, canvas: &Canvas) -> Result<()> {
        self.line()?;
        let scale = ((WIDTH - 2.0 * MARGIN) / canvas.width)
            .min((HEIGHT - 2.0 * MARGIN - 20.0) / canvas.height);
        if !scale.is_finite() || scale <= 0.0 {
            return Err(err("BOOK_CANVAS_SIZE"));
        }
        let width = canvas.width * scale;
        let height = canvas.height * scale;
        self.reserve(height + LINE)?;
        let x = (WIDTH - width) / 2.0;
        writeln!(
            self.current,
            "q {scale:.8} 0 0 -{scale:.8} {x:.5} {:.5} cm 1 J 1 j",
            self.y
        )?;
        self.current.push_str(&canvas.content);
        self.current.push_str("\nQ\n");
        self.y -= height + LINE;
        self.page_damaged |= canvas.damaged;
        Ok(())
    }
    fn image(&mut self, image: raster::Image<'_>) -> Result<()> {
        self.line()?;
        let scale = ((WIDTH - 2.0 * MARGIN) / image.width as f64)
            .min((HEIGHT - 2.0 * MARGIN - 30.0) / image.height as f64)
            .min(0.75);
        let width = image.width as f64 * scale;
        let height = image.height as f64 * scale;
        self.reserve(height + LINE)?;
        let x = (WIDTH - width) / 2.0;
        let y = self.y - height;
        let id = self.pdf.image(&image)?;
        writeln!(
            self.current,
            "q {width:.5} 0 0 {height:.5} {x:.5} {y:.5} cm /I{id} Do Q"
        )?;
        self.images.push(id);
        self.y -= height + LINE;
        Ok(())
    }
    fn complete(mut self, unlocated: usize) -> Result<Report> {
        self.page()?;
        if self.pages == 0 {
            return Err(err("BOOK_NO_EXPORT_CONTENT"));
        }
        self.pdf.finish()?;
        Ok(Report {
            pages: self.pages,
            damaged: self.damaged,
            unlocated,
        })
    }
}
struct Canvas {
    width: f64,
    height: f64,
    content: String,
    damaged: bool,
}
fn has_position(spans: &[kfx::TextSpan], position: u64) -> bool {
    spans
        .iter()
        .any(|s| s.start <= position && position < s.end)
}
pub fn export(
    source: &[u8],
    notebook: &Notebook,
    tsv: &str,
    path: &Path,
    summary: bool,
) -> Result<Report> {
    let book = kfx::reflow_book(source)?;
    let entities = if summary {
        Vec::new()
    } else {
        kfx::entities(source)?
    };
    let symbols = if summary {
        BTreeMap::new()
    } else {
        kfx::symbols(source)?
    };
    let mut decoder = raster::Decoder::new(path);
    let mut image_index = 0usize;
    let mut annotations = marks(tsv)?;
    let mut canvases = BTreeMap::<String, Canvas>::new();
    for (id, page) in notebook.page_entries()? {
        let (w, h, content, damaged) = notebook.render_layer(page, true)?;
        if !content.trim().is_empty() || damaged {
            canvases.insert(
                id,
                Canvas {
                    width: w,
                    height: h,
                    content,
                    damaged,
                },
            );
        }
    }
    let mut note_ids = BTreeSet::new();
    for mark in &mut annotations {
        mark.located = has_position(&book.spans, mark.start)
            && (mark.kind == Kind::Canvas || has_position(&book.spans, mark.end - 1));
        if let Some(note) = &mark.note {
            if !note_ids.insert(note.clone()) {
                return Err(err("BOOK_DUPLICATE_CANVAS"));
            }
            mark.located &= canvases.contains_key(note);
        }
    }
    let mut unlocated = annotations.iter().filter(|m| !m.located).count();
    unlocated += canvases.keys().filter(|id| !note_ids.contains(*id)).count();
    let mut selected = Vec::<(u64, u64)>::new();
    if summary {
        for mark in annotations.iter().filter(|m| m.located) {
            if mark.kind == Kind::Canvas {
                let span = book
                    .spans
                    .iter()
                    .find(|s| s.start <= mark.start && mark.start < s.end)
                    .unwrap();
                selected.push((span.start, span.end));
            } else {
                selected.push((mark.start, mark.end));
            }
        }
    }
    let mut layout = Layout::new(path)?;
    let mut last_section = None;
    let mut previously_selected = false;
    for span in &book.spans {
        if last_section != Some(span.section) {
            if last_section.is_some() {
                layout.gap()?;
            }
            previously_selected = false;
            last_section = Some(span.section);
        }
        for (offset, ch) in span.text.chars().enumerate() {
            if !summary {
                while let Some(image) = book.images.get(image_index) {
                    if image.pid > span.start + offset as u64 {
                        break;
                    }
                    let raw = kfx::raw_image(&entities, &symbols, image.resource_id)?;
                    layout.image(decoder.decode(raw)?)?;
                    image_index += 1;
                }
            }
            let pid = if span.start < span.end {
                Some(span.start + offset as u64)
            } else {
                None
            };
            let chosen = !summary
                || pid.map_or_else(
                    || {
                        selected
                            .iter()
                            .any(|(start, end)| *start < span.start && span.start < *end)
                    },
                    |p| selected.iter().any(|(start, end)| *start <= p && p < *end),
                );
            if !chosen {
                previously_selected = false;
                continue;
            }
            if !previously_selected && summary {
                layout.gap()?;
            }
            previously_selected = true;
            if let Some(pid) = pid {
                for annotation in annotations
                    .iter()
                    .filter(|m| m.located && m.kind == Kind::Canvas && m.start == pid)
                {
                    let canvas = canvases
                        .remove(annotation.note.as_ref().unwrap())
                        .ok_or_else(|| err("BOOK_DUPLICATE_CANVAS"))?;
                    layout.canvas(&canvas)?;
                }
            }
            let style = |kind: Kind| {
                pid.is_some_and(|p| {
                    annotations
                        .iter()
                        .any(|m| m.located && m.kind == kind && m.start <= p && p < m.end)
                })
            };
            layout.glyph(
                ch,
                style(Kind::Highlight),
                style(Kind::Underline),
                style(Kind::Circle),
            )?;
        }
    }
    if !summary {
        for image in &book.images[image_index..] {
            let raw = kfx::raw_image(&entities, &symbols, image.resource_id)?;
            layout.image(decoder.decode(raw)?)?;
        }
    }
    layout.complete(unlocated)
}
