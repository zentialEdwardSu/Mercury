# mercury-kfx

Rust command-line conversion engine for locally available Scribe content. The
engine opens source files read-only, performs offline decoding, and publishes
a PDF after conversion. Protected KFX containers, entity DRM declarations, and
encrypted PDFs are rejected before export.

## Build and test

For the target device, install the nightly ARMv7 hard-float musl Rust target.
The Rust crate links statically with its pure Rust Flate implementation.

```powershell
$env:CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER = 'rust-lld'
cargo +nightly build --release --target armv7-unknown-linux-musleabihf --offline
cargo +nightly test --offline
python tests/notebook.py
```

The Python test constructs synthetic SQLite KDF, binary Ion, KFX containers, PDF
originals and local mappings. No device or personal document is needed.
PyMuPDF is optional for additional rendering and searchable-text assertions.

## Command contract

| Command | Inputs | Output |
| --- | --- | --- |
| `inspect` | `<nbk>` | JSON including `pages` and `trailing_blank` |
| `notebook` | `<nbk> <output.pdf>` | All notebook pages in reading order |
| `annotated` | `<file.kfx-or-pdf> <ink.nbk> <mapping.tsv> <output.pdf>` | Original PDF with vector, printable ink annotations |
| `book` | `<file.kfx> <ink.nbk> <mapping.tsv> <output.pdf>` | Reflowed original text and images, with inline ink and text annotations |
| `summary` | `<file.kfx> <ink.nbk> <mapping.tsv> <output.pdf>` | Marked ranges and the context of located inline ink |
| `inspect-position-map` | `<file.kfx>` | JSON including `pages` and `contiguous` |
| `inspect-kfx`, `inspect-book` | `<file.kfx>` | Container counts and structural diagnostics |
| `diagnose`, `diagnose-layout`, `diagnose-render`, `diagnose-overlay` | `<nbk>` | Structural diagnostics without note IDs or text |
| `original-pdf` | `<file.kfx> <output.pdf>` | Unique embedded original PDF bytes |

Export commands emit one JSON object on success, for example:

```json
{"pages":16,"damaged":[],"unlocated":0}
```

`damaged` contains one-based output page indices. A corrupt, independently
identifiable stroke is dropped while other valid ink and all original pages are
preserved. `unlocated` is the number of meaningful canvases or text marks whose
location could not be established from the supplied mapping and KFX position
index. The client must withhold any output with either of these warnings until
the sender explicitly accepts the partial conversion. Page-identity failures,
missing originals, structural failures, and incompatible templates are fatal.

An error returns nonzero with a diagnostic beginning with `ERROR:` on stderr.
An existing output path is refused. Temporary output files are cleaned on
ordinary errors. An interrupted process can leave its task-specific
`.partial` or `.images` file or directory, which the task owner should clean
when restarting. A 1 GiB maximum is applied to generated PDFs. A notebook with
pending WAL, journal, or action records is refused until device writes settle.

### Fixed-layout annotation mapping

A UTF-8 TSV contains one entry for each note. Accepted forms are:

```text
page<TAB>one-based verified original PDF page index<TAB>note-id
pid<TAB>zero-based original KFX position ID<TAB>note-id
```

When using `pid`, the source must include the modern section position map
(`$265` and `$609`). The converter validates its continuous section boundaries
and checks the section count against the underlying PDF page count. A caller
providing `page` must obtain that page index from its verified document record.

### Reflowable-book annotation mapping

A UTF-8 TSV contains four tab-separated fields, sorted by ascending start
position:

```text
HIGHLIGHT<TAB>start-PID<TAB>end-PID<TAB>-
UNDERLINE<TAB>start-PID<TAB>end-PID<TAB>-
CIRCLE<TAB>start-PID<TAB>end-PID<TAB>-
HANDWRITTENINLINENOTE<TAB>start-PID<TAB>end-PID<TAB>note-id
```

Start positions are inclusive and end positions are exclusive. Identical start
and end positions represent a single position. The device's annotation-source
layer supplies the actual note IDs and original KFX positions. The converter
does not infer note IDs or page numbers from string proximity.

## Format subset and limitations

- Notebook KDF: SQLite b-tree records, overflow pages and index pages, KDF
  metadata framing, fragment deltas, binary Ion, local symbols and EID
  translations. Page order is read from the notebook's section reading order.
  Blank pages survive export. Basic vector NMDL brushes retain thickness,
  grayscale density and highlighter opacity. Pencil grain is approximated.
  Blank templates are supported. Other template backgrounds, unusual layout
  types and unsupported strokes report errors or damaged-page warnings.
- Fixed-layout PDF: unprotected original PDF in a KFX raw resource, classic
  cross-reference tables and supported Flate xref/object streams. Existing
  original text and objects are preserved using incremental PDF updates. Ink
  is written as a printable vector Stamp appearance. PDF page rotation is
  accounted for. If a mapped stroke would cross the visible page boundary,
  conversion stops with `PDF_INK_OUTSIDE_PAGE`. Hybrid xref files, uncommon
  xref filters and escaped dictionary names are currently unsupported.
- Reflowable KFX: modern section-position maps, text story fragments and
  referenced JPEG/JPEG-XR images. Text is reflowed into readable pages. Exact
  element offsets map the four annotation types to their source text positions.
  Inline canvases occur before the glyph at their anchor PID. Overlapping
  summary selections are emitted once in original reading order. Unmapped
  source characters are preserved as text without assigning fabricated PIDs.
  Legacy maps, conditional layouts, missing resources, unsupported image formats
  and non-BMP characters fail explicitly. Full CSS/typography reproduction,
  complex graphical layouts and original chapter pagination are outside this
  subset. Reader page numbers differ from source Kindle positions.
- Reflowable PDF uses the standard nonembedded STSong-Light CJK font with a
  Unicode CMap. The exported text was extracted and rendered correctly with
  PyMuPDF. Support for that standard CJK font still depends on the target PDF
  viewer. Windows and Android viewer verification remains important because
  glyph substitution and standard-font availability vary. If a viewer fails to
  render Chinese text, the client should report an unreadable result.
- JPEG data is embedded directly. JPEG-XR uses a local decoder executable
  supporting `-i <input.jxr> -o <output.bmp> -c 0` (24-bit BGR output). On
  Kindle, place the packaged `mercury-jxr` beside the Rust executable or set
  `MERCURY_JXR_DECODER`. On Windows, JxrDecApp.exe can be used through the
  same environment variable or PATH. The converter checks source size and
  image dimensions, enforces a 60-second process timeout and output bound, and
  streams BMP scanlines into compressed PDF image data. It invokes the decoder
  directly with local temporary paths and no network calls. A missing decoder
  yields `KFX_JXR_DECODER_MISSING`.

The format implementation was informed by the upstream
Jenyk/scribe-local-export [kfxlib](https://github.com/Jenyk/scribe-local-export/tree/28bc8d6c47522738e776b62db9cc51e57355d9bc/kfxlib) KDF/KFX
readers and notebook rendering code. No protected content is decrypted.

## Validation

Native Rust unit tests and synthetic integration tests pass. Synthetic cases
exercise KDF framing, overflow, delta replacement, blank-page retention,
partial stroke recovery, pending-action refusal, output-path collision,
protected entities and encrypted PDF refusal, classic PDF annotation overlay,
90-degree page rotation, searchable CJK reflow, and all four annotation types.

The following local device-origin fixtures were converted successfully. This
table contains only structural counts and no document identifiers.

| Export | Pages | Damaged / unlocated | Verification |
| --- | ---: | --- | --- |
| Notebook | 16 | 0 / 0 | 15 vector-ink pages; final page blank |
| Annotated PDF | 15 | 0 / 0 | Original text on all pages; mapped ink visible on one page |
| Whole reflowable book | 92 | 0 / 0 | 27 image resources, searchable CJK text, 23 mapped annotations |
| Annotation summary | 3 | 0 / 0 | Searchable CJK excerpts and vector annotations |

The packaged ARMv7 musl binary and JPEG XR helper produced byte-identical PDFs
on the Scribe and Windows for the four fixtures above. Visual checks in each
target PDF viewer remain a separate acceptance step.
