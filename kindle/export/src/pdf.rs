use crate::{err, Result};
use flate2::{write::ZlibEncoder, Compression};
use std::{
    fs::File,
    io::{Seek, Write},
    path::Path,
};

pub struct Pdf {
    out: File,
    offsets: Vec<u64>,
    pages: Vec<usize>,
    font: Option<usize>,
}
impl Pdf {
    pub fn new(path: &Path) -> Result<Self> {
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        out.write_all(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")?;
        Ok(Self {
            out,
            offsets: vec![0; 3],
            pages: Vec::new(),
            font: None,
        })
    }
    fn object(&mut self, id: usize, data: &[u8]) -> Result<()> {
        if self.offsets.len() <= id {
            self.offsets.resize(id + 1, 0)
        }
        self.offsets[id] = self.out.stream_position()?;
        write!(self.out, "{id} 0 obj\n")?;
        self.out.write_all(data)?;
        self.out.write_all(b"\nendobj\n")?;
        if self.out.stream_position()? > (1 << 30) {
            return Err(err("PDF_TOO_LARGE"));
        }
        Ok(())
    }
    pub fn page(&mut self, w: f64, h: f64, data: &str) -> Result<()> {
        let scale = 72.0 / 2520.0;
        let contents = self.offsets.len();
        let page = contents + 1;
        let stream = format!(
            "q {scale:.8} 0 0 -{scale:.8} 0 {:.6} cm\n1 J 1 j\n{data}\nQ\n",
            h * scale
        );
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(stream.as_bytes())?;
        let compressed = encoder.finish()?;
        let mut object = format!(
            "<< /Length {} /Filter /FlateDecode >>\nstream\n",
            compressed.len()
        )
        .into_bytes();
        object.extend_from_slice(&compressed);
        object.extend_from_slice(b"\nendstream");
        self.object(contents, &object)?;
        self.object(page,format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.6} {:.6}] /Resources << /ExtGState << /Highlight << /ca 0.2 /CA 0.2 >> >> >> /Contents {contents} 0 R >>",w*scale,h*scale).as_bytes())?;
        self.pages.push(page);
        Ok(())
    }
    fn cjk_font(&mut self) -> Result<usize> {
        if let Some(id) = self.font {
            return Ok(id);
        }
        let cmap_id = self.offsets.len();
        let cmap=b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /MercuryUnicode def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n3 beginbfrange\n<0000> <D7FF> <0000>\n<E000> <FFFE> <E000>\n<FFFF> <FFFF> <FFFF>\nendbfrange\nendcmap\nCMapName currentdict /CMap defineresource pop\nend end\n";
        let mut object = format!("<< /Length {} >>\nstream\n", cmap.len()).into_bytes();
        object.extend_from_slice(cmap);
        object.extend_from_slice(b"endstream");
        self.object(cmap_id, &object)?;
        let descriptor = self.offsets.len();
        self.object(descriptor,b"<< /Type /FontDescriptor /FontName /STSong-Light /Flags 6 /FontBBox [-250 -250 1200 1100] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 880 /StemV 80 >>")?;
        let cid = self.offsets.len();
        self.object(cid,format!("<< /Type /Font /Subtype /CIDFontType0 /BaseFont /STSong-Light /CIDSystemInfo << /Registry (Adobe) /Ordering (GB1) /Supplement 4 >> /FontDescriptor {descriptor} 0 R /DW 1000 >>").as_bytes())?;
        let font = self.offsets.len();
        self.object(font,format!("<< /Type /Font /Subtype /Type0 /BaseFont /STSong-Light /Encoding /UniGB-UCS2-H /DescendantFonts [{cid} 0 R] /ToUnicode {cmap_id} 0 R >>").as_bytes())?;
        self.font = Some(font);
        Ok(font)
    }
    pub fn text_page(&mut self, w: f64, h: f64, data: &str, images: &[usize]) -> Result<()> {
        let font = self.cjk_font()?;
        let contents = self.offsets.len();
        let page = contents + 1;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data.as_bytes())?;
        let compressed = encoder.finish()?;
        let mut object = format!(
            "<< /Length {} /Filter /FlateDecode >>\nstream\n",
            compressed.len()
        )
        .into_bytes();
        object.extend_from_slice(&compressed);
        object.extend_from_slice(b"\nendstream");
        self.object(contents, &object)?;
        let image_resources = images
            .iter()
            .map(|id| format!("/I{id} {id} 0 R"))
            .collect::<Vec<_>>()
            .join(" ");
        self.object(page,format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.6} {h:.6}] /Resources << /Font << /F {font} 0 R >> /XObject << {image_resources} >> /ExtGState << /Highlight << /ca 0.2 /CA 0.2 >> >> >> /Contents {contents} 0 R >>").as_bytes())?;
        self.pages.push(page);
        Ok(())
    }
    pub fn image(&mut self, image: &crate::raster::Image<'_>) -> Result<usize> {
        let id = self.offsets.len();
        let filter = if image.jpeg {
            "/DCTDecode"
        } else {
            "/FlateDecode"
        };
        let payload = image.bytes.as_ref();
        let color = if image.components == 1 {
            "/DeviceGray"
        } else {
            "/DeviceRGB"
        };
        let mut object=format!("<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {color} /BitsPerComponent 8 /Filter {filter} /Length {} >>\nstream\n",image.width,image.height,payload.len()).into_bytes();
        object.extend_from_slice(payload);
        object.extend_from_slice(b"\nendstream");
        self.object(id, &object)?;
        Ok(id)
    }
    pub fn finish(mut self) -> Result<()> {
        if self.pages.is_empty() {
            return Err(err("NO_PAGES"));
        }
        self.object(1, b"<< /Type /Catalog /Pages 2 0 R >>")?;
        let kids = self
            .pages
            .iter()
            .map(|p| format!("{p} 0 R"))
            .collect::<Vec<_>>()
            .join(" ");
        self.object(
            2,
            format!(
                "<< /Type /Pages /Count {} /Kids [{kids}] >>",
                self.pages.len()
            )
            .as_bytes(),
        )?;
        let xref = self.out.stream_position()?;
        write!(
            self.out,
            "xref\n0 {}\n0000000000 65535 f \n",
            self.offsets.len()
        )?;
        for p in &self.offsets[1..] {
            writeln!(self.out, "{p:010} 00000 n ")?
        }
        write!(
            self.out,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            self.offsets.len()
        )?;
        self.out.sync_all()?;
        Ok(())
    }
}
