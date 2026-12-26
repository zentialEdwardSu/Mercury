//! Exercise the public document checks with isolated files, including bad headers.
use mercury_core::book::{self, UNSUPPORTED};
use mercury_test_fixtures::{epub, palm, pdf, write_sized_pdf};
use std::io::Write;

fn validate(name: &str, bytes: &[u8], kindle: bool) -> Result<String, &'static str> {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(bytes).unwrap();
    book::validate_for(name, &mut file, kindle).map(|offer| offer.kind)
}

#[test]
fn kindle_accepts_supported_documents() {
    for (name, bytes, kind) in [
        ("近传.PDF", pdf(), "pdf"),
        ("Demo.MOBI", palm(6), "mobi"),
        ("Demo.azw3", palm(8), "azw3"),
        ("x.txt", b"hello".to_vec(), "txt"),
        ("x.kfx", b"CONT".to_vec(), "kfx"),
    ] {
        assert_eq!(validate(name, &bytes, true).unwrap(), kind, "{name}");
    }
}

#[tokio::test]
async fn epub_uses_the_general_route_only() {
    let bytes = epub().await;
    assert_eq!(validate("Book.epub", &bytes, false).unwrap(), "file");
    assert_eq!(validate("Book.epub", &bytes, true), Err(UNSUPPORTED));
}

#[test]
fn kindle_rejects_invalid_pdfs() {
    let bytes = pdf();
    let mut bad_offset = bytes.clone();
    let offset = bad_offset
        .windows(9)
        .position(|w| w == b"startxref")
        .unwrap();
    bad_offset.truncate(offset);
    bad_offset.extend_from_slice(b"startxref\n9999999\n%%EOF\n");
    for (case, data) in [
        ("empty", Vec::new()),
        ("script", b"#!/bin/sh\nexit 0\n".to_vec()),
        ("prefix", [b"X", bytes.as_slice()].concat()),
        ("trailing bytes", [bytes.as_slice(), b"x"].concat()),
        ("xref out of bounds", bad_offset),
    ] {
        assert_eq!(validate("x.pdf", &data, true), Err(UNSUPPORTED), "{case}");
    }
}

#[test]
fn sized_pdf_preserves_offsets_and_exact_length() {
    let mut bytes = Vec::new();
    assert!(write_sized_pdf(&mut bytes, 1).is_err());
    assert!(bytes.is_empty());
    write_sized_pdf(&mut bytes, 65_537).unwrap();
    assert_eq!(bytes.len(), 65_537);
    let text = std::str::from_utf8(&bytes).unwrap();
    let xref: usize = text.lines().rev().nth(1).unwrap().parse().unwrap();
    assert!(text[xref..].starts_with("xref\n"));
    assert_eq!(validate("padded.pdf", &bytes, true).unwrap(), "pdf");
}

#[test]
fn kindle_rejects_invalid_palm_records() {
    for (case, name, mut bytes, offset, replacement) in [
        ("encrypted", "x.mobi", palm(6), 108, &1u16.to_be_bytes()[..]),
        ("record order", "x.azw3", palm(8), 86, &96u32.to_be_bytes()),
        (
            "chained database",
            "x.mobi",
            palm(6),
            72,
            &1u32.to_be_bytes(),
        ),
        ("DRM", "x.azw3", palm(8), 96 + 172, &1u32.to_be_bytes()),
        (
            "text overflow",
            "x.mobi",
            palm(6),
            100,
            &8193u32.to_be_bytes(),
        ),
        (
            "missing EXTH",
            "x.azw3",
            palm(8),
            96 + 128,
            &64u32.to_be_bytes(),
        ),
    ] {
        bytes[offset..offset + replacement.len()].copy_from_slice(replacement);
        assert_eq!(validate(name, &bytes, true), Err(UNSUPPORTED), "{case}");
    }
    assert_eq!(validate("hybrid.mobi", &palm(7), true), Err(UNSUPPORTED));
    assert_eq!(validate("misnamed.mobi", &palm(8), true), Err(UNSUPPORTED));

    let mut hybrid = palm(6);
    let text = u32::from_be_bytes(hybrid[86..90].try_into().unwrap()) as usize;
    hybrid.truncate(text);
    hybrid.extend_from_slice(b"BOUNDARY");
    assert_eq!(validate("boundary.mobi", &hybrid, true), Err(UNSUPPORTED));
}

#[test]
fn unsafe_names_are_rejected_before_publication() {
    for name in [
        "bad\u{2066}.pdf",
        "bad\u{2215}x.pdf",
        "bad\u{a0}x.pdf",
        "../book.pdf",
        "a\\b.pdf",
        "C:book.pdf",
        ".pdf",
        "NUL.pdf",
        "Lpt1.PDF",
        "x\u{202e}.pdf",
        "x／y.pdf",
        "a.pdf ",
        "x\0.pdf",
    ] {
        for kindle in [true, false] {
            assert_eq!(
                book::canonical(name, kindle),
                Err("unsafe_name"),
                "{name:?}"
            );
        }
    }
    for name in [
        "x.sh",
        "x.exe",
        "x.apk",
        "x.bin",
        "x.zip",
        "book.pdf.sh",
        "app.sh.pdf",
        "a.exe.epub",
        "book",
    ] {
        assert_eq!(book::kind(name), Err(UNSUPPORTED), "{name:?}");
    }
}
