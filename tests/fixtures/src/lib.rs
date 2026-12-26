//! Small documents shared by the transfer tests, Kindle tests and device check.
//! Generate the bytes in memory so each caller controls its own temporary files.

use async_zip::{Compression, ZipEntryBuilder, base::write::ZipFileWriter};
use std::io::{self, Write};

/// A one-page PDF with real object offsets and a cross-reference table.
pub fn pdf() -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for object in [
        "/Type/Catalog /Pages 2 0 R",
        "/Type/Pages /Kids[3 0 R] /Count 1",
        "/Type/Page /Parent 2 0 R /MediaBox[0 0 72 72]",
    ] {
        offsets.push(bytes.len());
        writeln!(bytes, "{} 0 obj\n<< {object} >>\nendobj", offsets.len()).unwrap();
    }
    let xref = bytes.len();
    bytes.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
    for offset in offsets {
        writeln!(bytes, "{offset:010} 00000 n ").unwrap();
    }
    writeln!(
        bytes,
        "trailer\n<</Size 4 /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF"
    )
    .unwrap();
    bytes
}

/// Pad before startxref so all PDF offsets stay valid, even for the 1 GiB test.
pub fn write_sized_pdf(mut out: impl Write, size: u64) -> io::Result<()> {
    let bytes = pdf();
    let mut remaining = size
        .checked_sub(bytes.len() as u64)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let at = bytes.windows(9).position(|w| w == b"startxref").unwrap();
    out.write_all(&bytes[..at])?;
    let padding = [b'\n'; 65536];
    while remaining > 0 {
        let n = remaining.min(padding.len() as u64) as usize;
        out.write_all(&padding[..n])?;
        remaining -= n as u64;
    }
    out.write_all(&bytes[at..])
}

/// PalmDB with a PalmDOC/MOBI header record and one uncompressed text record.
pub fn palm(version: u32) -> Vec<u8> {
    const TEXT: &[u8] = b"<html><body>Hello</body></html>";
    const RECORD: usize = 96;
    const MOBI: usize = RECORD + 16;
    const TITLE: usize = MOBI + 232;
    const BODY: usize = TITLE + 4;
    let mut data = vec![0; BODY];
    data[..4].copy_from_slice(b"Demo");
    data[60..68].copy_from_slice(b"BOOKMOBI");
    data[76..78].copy_from_slice(&2u16.to_be_bytes());
    data[78..82].copy_from_slice(&(RECORD as u32).to_be_bytes());
    data[86..90].copy_from_slice(&(BODY as u32).to_be_bytes());
    data[90..94].copy_from_slice(&1u32.to_be_bytes());

    let mut header = &mut data[RECORD..MOBI];
    for word in [1u16, 0, 0, TEXT.len() as u16, 1, 4096, 0, 0] {
        header.write_all(&word.to_be_bytes()).unwrap();
    }
    data[MOBI..MOBI + 4].copy_from_slice(b"MOBI");
    let mut fields = &mut data[MOBI + 4..MOBI + 24];
    for word in [232, 2, 65001, 123, version] {
        fields.write_all(&word.to_be_bytes()).unwrap();
    }
    data[MOBI + 68..MOBI + 72].copy_from_slice(&((TITLE - RECORD) as u32).to_be_bytes());
    data[MOBI + 72..MOBI + 76].copy_from_slice(&4u32.to_be_bytes());
    data[TITLE..].copy_from_slice(b"Demo");
    data.extend_from_slice(TEXT);
    data
}

/// EPUB is an ordinary file on general routes. Keep mimetype first and uncompressed.
pub async fn epub() -> Vec<u8> {
    let mut archive = ZipFileWriter::new(Vec::new()).force_no_zip64();
    for (name, contents) in [
        ("mimetype", "application/epub+zip"),
        (
            "META-INF/container.xml",
            r#"<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#,
        ),
        (
            "book.opf",
            r#"<package version="3.0" xmlns="http://www.idpf.org/2007/opf" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">demo</dc:identifier><dc:title>Book</dc:title><dc:language>en</dc:language>
    <meta property="dcterms:modified">2020-01-01T00:00:00Z</meta>
  </metadata>
  <manifest><item id="one" href="chapter.xhtml" media-type="application/xhtml+xml" properties="nav"/></manifest>
  <spine><itemref idref="one"/></spine>
</package>"#,
        ),
        (
            "chapter.xhtml",
            r##"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
  <head><title>Book</title></head>
  <body><nav epub:type="toc"><ol><li><a href="#start">Book</a></li></ol></nav><p id="start">Hello</p></body>
</html>"##,
        ),
    ] {
        archive
            .write_entry_whole(
                ZipEntryBuilder::new(name.into(), Compression::Stored),
                contents.as_bytes(),
            )
            .await
            .unwrap();
    }
    archive.close().await.unwrap()
}
