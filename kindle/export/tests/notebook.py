"""Integration fixture: a real SQLite KDF schema with binary Ion and vectors."""
import contextlib
import json
import pathlib
import re
import zlib
import sqlite3
import subprocess
import tempfile

BASE = pathlib.Path(__file__).resolve().parents[1]


def vu(value):
    digits = [value & 127]
    while value >> 7:
        value >>= 7
        digits.append(value & 127)
    digits[0] |= 128
    return bytes(reversed(digits))


def typed(typ, payload):
    if len(payload) < 14:
        return bytes([typ * 16 + len(payload)]) + payload
    return bytes([typ * 16 + 14]) + vu(len(payload)) + payload


def integer(n):
    return typed(2, n.to_bytes((n.bit_length() + 7) // 8, "big"))


def symbol(n):
    return typed(7, n.to_bytes((n.bit_length() + 7) // 8, "big"))


def string(s):
    return typed(8, s.encode())


def struct(fields):
    return typed(13, b"".join(vu(k) + val for k, val in fields.items()))


def array(values):
    return typed(11, b"".join(values))


def annotated(kind, value):
    code = vu(kind)
    return b"\xe0\x01\x00\xea" + typed(14, vu(len(code)) + code + value)


def fixture(path, broken=False, fingerprint=False, centered=False):
    names = [
        "nmdl.canvas_width", "nmdl.canvas_height", "nmdl.normalized_ppi",
        "nmdl.type", "nmdl.stroke", "nmdl.brush_type", "nmdl.color",
        "nmdl.thickness", "nmdl.stroke_bounds", "nmdl.stroke_points",
        "nmdl.num_points", "nmdl.position_x", "nmdl.position_y",
        "nmdl.thickness_adjust_factor", "nmdl.density_adjust_factor",
    ]
    sid = {name: 835 + i for i, name in enumerate(names)}
    names_field = array([string(name) for name in names])
    symbols = annotated(3, struct({
        6: array([struct({4: string("YJ_symbols"), 5: integer(10), 8: integer(825)})]),
        7: names_field,
    }))
    root = annotated(538, struct({
        169: array([struct({170: array([string("second"), string("first")])})])
    }))
    def make_stroke(corrupt):
        return struct({
        159: symbol(270), sid["nmdl.type"]: symbol(sid["nmdl.stroke"]),
        sid["nmdl.brush_type"]: integer(0), sid["nmdl.color"]: integer(0),
        sid["nmdl.thickness"]: integer(85),
        sid["nmdl.stroke_bounds"]: array([integer(n) for n in ([7000,10000,7100,10100] if centered else [100,100,200,200])]),
        sid["nmdl.stroke_points"]: struct({
            sid["nmdl.num_points"]: integer(3),
            sid["nmdl.position_x"]: typed(10, b"\x01\x01\x03\x00\x00\x00\x01\x00\x20"),
            sid["nmdl.position_y"]: typed(10, b"bad" if corrupt else b"\x01\x01\x03\x00\x00\x00\x01\x00\x20"),
        }),
    })
    stroke = make_stroke(broken)
    def page(content):
        return annotated(260, struct({
            sid["nmdl.canvas_width"]: integer(15624),
            sid["nmdl.canvas_height"]: integer(20832),
            sid["nmdl.normalized_ppi"]: integer(2520),
            141: array([struct({159: symbol(270), 146: array(content)})])
        }))

    with contextlib.closing(sqlite3.connect(path)) as conn:
        conn.execute("CREATE TABLE fragments(id char(40), payload_type char(10), payload_value blob, primary key(id))")
        conn.execute("CREATE TABLE local_delta_fragments(id char(40), payload_type char(10), payload_value blob, deleted smallint, primary key(id))")
        conn.execute("CREATE TABLE kfxid_translation(eid INTEGER, kfxid char(40), primary key(eid)) without rowid")
        conn.execute("CREATE TABLE local_action_fragments(action_id char(40), payload_type char(10), payload_value blob, primary key(action_id))")
        conn.executemany("INSERT INTO fragments VALUES (?,'blob',?)", [
            ("$ion_symbol_table", symbols), ("root", root), ("first", page([])),
            ("second", page([])), ("unused", bytes(12000)),
        ])
        conn.execute("INSERT INTO local_delta_fragments VALUES (?,'blob',?,0)", ("second", page([stroke, make_stroke(False)] if broken else [stroke])))
        conn.execute("INSERT INTO kfxid_translation VALUES (1,'first')")
        conn.commit()
    if fingerprint:
        raw = path.read_bytes()
        path.write_bytes(raw[:1024] + b"\xfa\x50\x0a\x5f" + bytes(1020) + raw[1024:])


def kfx_fixture(protected=False, pdf=b"%PDF-1.4\n%%EOF\n"):
    import struct as packmod
    ion_prefix = b"\xe0\x01\x00\xea"
    entity_info = ion_prefix + struct({410: integer(0), 411: integer(int(protected))})
    entity = b"ENTY" + packmod.pack("<HI", 1, 10 + len(entity_info)) + entity_info + pdf
    index = packmod.pack("<IIQQ", 1001, 417, 0, len(entity))
    container_info = ion_prefix + struct({410: integer(0), 411: integer(0), 413: integer(18), 414: integer(len(index))})
    header_size = 18 + len(index) + len(container_info)
    return b"CONT" + packmod.pack("<HIII", 2, header_size, 18 + len(index), len(container_info)) + index + container_info + entity


def reflow_fixture():
    import struct as packmod
    ivm = b"\xe0\x01\x00\xea"
    sample = "这是测试文档。示例段落。"
    section = 1001
    story = 1002
    eid = 1003
    fragments = [
        (348, 538, struct({169: array([struct({170: array([symbol(section)])})])})),
        (section, 260, struct({141: array([struct({159: symbol(270), 176: symbol(story)})])})),
        (story, 259, struct({176: symbol(story), 146: array([struct({159: symbol(269), 155: symbol(eid), 145: string(sample)})])})),
        (348, 265, struct({181: array([struct({174: symbol(section), 184: integer(0), 144: integer(len(sample))})])})),
        (section, 609, struct({174: symbol(section), 181: array([array([integer(0), integer(eid)]), array([integer(len(sample)), integer(0)])])})),
    ]
    payload = bytearray()
    index = bytearray()
    for eid, kind, value in fragments:
        entity_info = ivm + struct({410: integer(0), 411: integer(0)})
        entity = b"ENTY" + packmod.pack("<HI", 1, 10 + len(entity_info)) + entity_info + ivm + value
        index.extend(packmod.pack("<IIQQ", eid, kind, len(payload), len(entity)))
        payload.extend(entity)
    info = ivm + struct({410: integer(0), 411: integer(0), 413: integer(18), 414: integer(len(index))})
    header_size = 18 + len(index) + len(info)
    return b"CONT" + packmod.pack("<HIII", 2, header_size, 18 + len(index), len(info)) + index + info + payload


def original_pdf():
    content = b"BT /F1 12 Tf 20 40 Td (Original text) Tj ET"
    objects = {
        1: b"<< /Type /Catalog /Pages 2 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 400 600] >>",
        3: b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
        4: b"<< /Type /Page /Parent 2 0 R /Rotate 90 /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
        5: b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        6: f"<< /Length {len(content)} >>\nstream\n".encode() + content + b"\nendstream",
    }
    out = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for idx, value in objects.items():
        offsets.append(len(out))
        out.extend(f"{idx} 0 obj\n".encode() + value + b"\nendobj\n")
    xref = len(out)
    out.extend(f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode())
    for offset in offsets[1:]:
        out.extend(f"{offset:010d} 00000 n \n".encode())
    out.extend(f"trailer\n<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    return bytes(out)


def check_selection(binary, temp, notebook, source, ink, mapping):
    def convert(args, name, *options, fails=False):
        out = temp / name
        result = subprocess.run([binary, *args, out, *options], capture_output=True, text=True)
        if fails:
            assert result.returncode and not out.exists(), result
            return
        assert result.returncode == 0, result.stderr
        return out, json.loads(result.stdout)

    book = ["notebook", notebook]
    blank, report = convert(book, "blank.pdf", "--pages", "2", "2")
    assert report == {"pages": 1, "damaged": [], "unlocated": 0}
    assert b"/Count 1" in blank.read_bytes()
    _, report = convert(book, "ink.pdf", "--pages", "2", "1")
    assert report["damaged"] == [1]
    for total, mask in [(2, "0"), (2, "4"), (2, "z"), (2, "11"), (3, "1")]:
        convert(book, "invalid.pdf", "--pages", str(total), mask, fails=True)

    annotated = ["annotated", source, ink, mapping]
    rotated, report = convert(annotated, "rotated.pdf", "--pages", "2", "2")
    assert report["pages"] == 1 and b"/Subtype /Stamp" in rotated.read_bytes()
    assert b"/Prev " not in rotated.read_bytes()
    unmarked, _ = convert(annotated, "unmarked.pdf", "--pages", "2", "1")
    assert b"/Subtype /Stamp" not in unmarked.read_bytes()
    for slot, args in enumerate([book, annotated, ["pdf", source]]):
        preview = temp / f"preview-{slot}"
        preview.mkdir()
        dummy, report = convert(args, preview / "preview.pdf", "--preview", "2", "1")
        assert report["pages"] == 2 and not dummy.exists()
        assert sorted(p.name for p in preview.iterdir()) == ["0.png", "1.png"]
        assert (preview / "0.png").read_bytes().startswith(b"\x89PNG")
    assert (temp / "preview-0/0.png").read_bytes() != (temp / "preview-0/1.png").read_bytes()
    assert (temp / "preview-1/1.png").read_bytes() != (temp / "preview-2/1.png").read_bytes()
    try:
        import fitz
    except ImportError:
        return
    with fitz.open(rotated) as doc:
        assert len(doc) == 1 and doc[0].rotation == 90
        assert doc[0].first_annot and "Original text" in doc[0].get_text()
        assert not doc.is_repaired
    with fitz.open() as doc:
        for n in range(12):
            page = doc.new_page()
            page.insert_text((80, 100), f"Distinct page {n+1:02d}")
        doc[0].insert_link({"kind": fitz.LINK_GOTO, "page": 1, "from": fitz.Rect(10, 10, 50, 50)})
        doc.set_metadata({"title": "Private document title"})
        raw = doc.tobytes(use_objstms=1)
    for suffix, data in [("pdf", raw), ("kfx", kfx_fixture(pdf=raw))]:
        path = temp / f"many.{suffix}"
        path.write_bytes(data)
        args = ["pdf", path]
        excerpt, report = convert(args, f"subset-{suffix}.pdf", "--pages", "12", "508")
        assert report["pages"] == 3 and b"Private document title" not in excerpt.read_bytes()
        with fitz.open(excerpt) as doc:
            assert not doc.is_repaired
            assert [p.get_text().strip() for p in doc] == ["Distinct page 01", "Distinct page 03", "Distinct page 12"]
            assert sum(doc.xref_is_stream(n) for n in range(1, doc.xref_length())) == 3
        preview = temp / f"tail-{suffix}"
        preview.mkdir()
        _, report = convert(args, preview / "preview.pdf", "--preview", "12", "10")
        assert report["pages"] == 3 and len(list(preview.glob("*.png"))) == 3
        assert path.read_bytes() == data


def main():
    subprocess.run(["cargo", "build", "--manifest-path", str(BASE / "Cargo.toml"), "--offline"], check=True)
    binary = BASE / "target" / "debug" / "mercury-kfx.exe"
    if not binary.exists():
        binary = binary.with_suffix("")
    with tempfile.TemporaryDirectory(dir=BASE) as temp:
        temp = pathlib.Path(temp)
        for wrapped in (False, True):
            nbk = temp / f"sample-{wrapped}.nbk"
            output = temp / f"sample-{wrapped}.pdf"
            fixture(nbk, fingerprint=wrapped)
            result = subprocess.run([binary, "inspect", nbk], capture_output=True, check=True, text=True)
            assert result.stdout.strip() == '{"pages":2,"trailing_blank":true}', result.stdout
            result = subprocess.run([binary, "notebook", nbk, output], capture_output=True, check=True, text=True)
            assert result.stdout.strip() == '{"pages":2,"damaged":[],"unlocated":0}', result.stdout
            raw = output.read_bytes()
            streams = re.findall(rb"stream\n(.*?)\nendstream", raw, re.DOTALL)
            assert b"/Count 2" in raw and any(b"132.0000 132.0000 l" in zlib.decompress(s) for s in streams)
        existing = (temp / "sample-True.pdf").read_bytes()
        result = subprocess.run([binary, "notebook", nbk, output], capture_output=True, text=True)
        assert result.returncode and "OUTPUT_EXISTS" in result.stderr
        assert output.read_bytes() == existing
        pending = temp / "pending.nbk"
        fixture(pending)
        with contextlib.closing(sqlite3.connect(pending)) as conn:
            conn.execute("INSERT INTO local_action_fragments VALUES ('action','blob',X'01')")
            conn.commit()
        result = subprocess.run([binary, "notebook", pending, temp / "pending.pdf"], capture_output=True, text=True)
        assert result.returncode and "NBK_PENDING_ACTIONS" in result.stderr
        assert not (temp / "pending.pdf").exists()
        bad = temp / "bad.nbk"
        output = temp / "bad.pdf"
        fixture(bad, broken=True)
        result = subprocess.run([binary, "notebook", bad, output], capture_output=True, text=True)
        assert result.returncode == 0 and result.stdout.strip() == '{"pages":2,"damaged":[1],"unlocated":0}' and output.exists()
        streams = re.findall(rb"stream\n(.*?)\nendstream", output.read_bytes(), re.DOTALL)
        assert any(b"132.0000 132.0000 l" in zlib.decompress(s) for s in streams)
        source = temp / "source.pdf"
        source.write_bytes(original_pdf())
        overlay_nbk = temp / "overlay.nbk"
        fixture(overlay_nbk, centered=True)
        mapping = temp / "mapping.tsv"
        mapping.write_text("page\t2\tsecond\n", encoding="utf-8")
        output = temp / "annotated.pdf"
        result = subprocess.run([binary, "annotated", source, overlay_nbk, mapping, output], capture_output=True, check=True, text=True)
        assert result.stdout.strip() == '{"pages":2,"damaged":[],"unlocated":0}'
        raw = output.read_bytes()
        assert raw.startswith(source.read_bytes()) and b"/Subtype /Stamp" in raw
        try:
            import fitz
        except ImportError:
            pass
        else:
            with fitz.open(output) as doc:
                assert len(doc) == 2
                assert all("Original text" in p.get_text() for p in doc)
                assert doc[0].first_annot is None
                assert doc[1].first_annot is not None
                assert doc[1].rotation == 90
                assert doc[1].get_pixmap(annots=True).samples != doc[1].get_pixmap(annots=False).samples
        check_selection(binary, temp, bad, source, overlay_nbk, mapping)
        encrypted = temp / "encrypted.pdf"
        encrypted.write_bytes(original_pdf().replace(b"/Root 1 0 R", b"/Root 1 0 R /Encrypt 7 0 R"))
        result = subprocess.run([binary, "annotated", encrypted, overlay_nbk, mapping, temp / "encrypted-output.pdf"], capture_output=True, text=True)
        assert result.returncode and "PROTECTED_CONTENT" in result.stderr
        assert not (temp / "encrypted-output.pdf").exists()
        ref = temp / "reflow.kfx"
        ref.write_bytes(reflow_fixture())
        mapping = temp / "reflow.tsv"
        mapping.write_text("HIGHLIGHT\t0\t2\t-\nUNDERLINE\t2\t4\t-\nHANDWRITTENINLINENOTE\t4\t4\tsecond\nCIRCLE\t5\t7\t-\n", encoding="utf-8")
        for export in ("summary", "book"):
            dest = temp / f"{export}.pdf"
            result = subprocess.run([binary, export, ref, overlay_nbk, mapping, dest], capture_output=True, check=True, text=True)
            assert '"damaged":[],"unlocated":0' in result.stdout
            try:
                import fitz
            except ImportError:
                pass
            else:
                with fitz.open(dest) as doc:
                    assert sum(bool(p.get_text()) for p in doc)>0
                    assert sum(bool(p.get_drawings()) for p in doc)>0
                    text = "".join(p.get_text() for p in doc)
                    assert "\ufffd" not in text
                    assert "这是测试" in text
        kfx = temp / "doc.kfx"
        pdf = temp / "original.pdf"
        kfx.write_bytes(kfx_fixture())
        result = subprocess.run([binary, "inspect-kfx", kfx], capture_output=True, check=True, text=True)
        assert result.stdout.strip() == '{"entities":1,"pdf_resources":1}'
        subprocess.run([binary, "original-pdf", kfx, pdf], capture_output=True, check=True)
        assert pdf.read_bytes() == b"%PDF-1.4\n%%EOF\n"
        kfx.write_bytes(kfx_fixture(protected=True))
        result = subprocess.run([binary, "inspect-kfx", kfx], capture_output=True, text=True)
        assert result.returncode and "PROTECTED_CONTENT" in result.stderr
    print("SQLite KDF/Ion notebook and KFX integration passed")


if __name__ == "__main__":
    main()
