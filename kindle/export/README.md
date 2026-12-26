# mercury-kfx

`mercury-kfx` turns Kindle Scribe notebooks, annotated PDFs and reflowable KFX books into PDFs. This Rust command-line tool runs offline and opens the original documents read-only. Protected KFX containers (`DRMION`), DRM entity declarations, and encrypted PDFs are rejected before export.

## Build and Test

Requires Rust nightly with target `armv7-unknown-linux-musleabihf` and `rust-lld`. The crate links statically using `flate2` with its pure-Rust backend.

Run these commands from `kindle/export/` in Windows PowerShell. The fixture script expects a Windows debug executable and cached Cargo dependencies.

```powershell
$env:CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER = 'rust-lld'
cargo +nightly build --release --target armv7-unknown-linux-musleabihf --locked
cargo +nightly test --locked
python tests/notebook.py
```

`tests/notebook.py` synthesizes SQLite KDF notebooks, binary Ion fragments, KFX containers, PDF originals, and mapping TSVs; no device or personal documents are required. PyMuPDF is optional for additional rendering and searchable-text assertions.

## Command Contract

See the [command-line parser](src/main.rs) for argument handling.

| Subcommand | Arguments | Output |
| --- | --- | --- |
| `inspect` | `<nbk>` | JSON with `pages` and `trailing_blank` |
| `inspect-pdf` | `<file.kfx-or-pdf>` | JSON with the original PDF page count |
| `pdf` | `<file.kfx-or-pdf> <output.pdf>` | Exports original PDF pages without a separate ink notebook |
| `notebook` | `<nbk> <output.pdf>` | Exports notebook pages in section reading order |
| `annotated` | `<file.kfx-or-pdf> <ink.nbk> <mapping.tsv> <output.pdf>` | Original PDF with printable vector ink overlays |
| `book` | `<file.kfx> <ink.nbk> <mapping.tsv> <output.pdf>` | Reflowed text and images with inline ink and text annotations |
| `summary` | `<file.kfx> <ink.nbk> <mapping.tsv> <output.pdf>` | Marked text ranges and context around located inline ink |
| `inspect-position-map` | `<file.kfx>` | JSON with `pages` and `contiguous` |
| `inspect-kfx` | `<file.kfx>` | JSON with `entities` and `pdf_resources` |
| `inspect-book` | `<file.kfx>` | Structural book diagnostics JSON |
| `diagnose`, `diagnose-layout`, `diagnose-render`, `diagnose-overlay` | `<nbk>` | Structural diagnostics without note IDs or text |
| `original-pdf` | `<file.kfx> <output.pdf>` | Extracts embedded original PDF (`{"bytes": N}`) |

For `notebook`, `pdf` and `annotated`, append `--pages <source-count> <hex-mask>` to export selected pages in reading order. Each digit covers four consecutive source pages, with the first page in the low bit. For example, `--pages 12 508` selects pages 1, 3 and 12. The mask must cover exactly the document, with zero padding in the last digit. Empty selections and invalid page counts fail. The limit is 100,000 source pages.

Alternatively, `--preview <source-count> <first-page>` renders up to nine pages starting at the 1-based page number. Give each request an empty private directory for its output path. The converter uses Hayro to render the excerpt as numbered PNGs starting at `0.png` and discards the temporary PDF. The agent releases the directory on navigation, conversion or detach.

Partial PDF exports rebuild the page tree and copy referenced objects into a fresh document. This retains page content, resources, rotation and ink without appending the original PDF. Document-level metadata and bookmarks are omitted. Whole PDF exports keep the original incremental update behavior.

Export commands (`notebook`, `pdf`, `annotated`, `book`, `summary`) print a single JSON object to stdout on success:

```json
{"pages":16,"damaged":[],"unlocated":0}
```

- `damaged`: 1-based output page numbers where one or more corrupt, independently identifiable strokes were dropped while preserving valid ink. For excerpts the agent maps these back to source page numbers for the warning.
- `unlocated`: count of meaningful canvases or text marks whose target position could not be resolved from the mapping and KFX position index.
- Callers must withhold output whenever `damaged` is non-empty or `unlocated > 0` until the sender explicitly approves the partial export. Page-identity mismatches, missing originals, structural errors, and unsupported templates are fatal.

Failures exit with code `1` and print `ERROR:<CODE>` on stderr. Existing output paths are refused (`OUTPUT_EXISTS`). Generated PDFs are capped at `1 GiB`. Notebooks with non-empty `-wal` / `-journal` sidecars or pending `local_action_fragments` are refused until device writes settle. Ordinary failures clean up temporary files; an interrupted process may leave task-specific `.partial` or `.images` files for the caller to remove on restart.

### Fixed-Layout Annotation Mapping (`annotated`)

UTF-8 TSV with one record per note:

```text
page<TAB><1-based-original-pdf-page><TAB><note-id>
pid<TAB><0-based-kfx-position-id><TAB><note-id>
```

Using `pid` requires a modern section position map (`$265` / `$609`) with continuous section boundaries matching the underlying PDF page count. Using `page` requires a verified page index from the device annotation database.

### Reflowable Book Annotation Mapping (`book`, `summary`)

UTF-8 TSV with four tab-separated fields sorted by ascending start PID (start inclusive, end exclusive; equal start/end denotes a single position):

```text
HIGHLIGHT<TAB><start-pid><TAB><end-pid><TAB>-
UNDERLINE<TAB><start-pid><TAB><end-pid><TAB>-
CIRCLE<TAB><start-pid><TAB><end-pid><TAB>-
HANDWRITTENINLINENOTE<TAB><start-pid><TAB><end-pid><TAB><note-id>
```

The device annotation layer supplies exact note IDs and source KFX PIDs; `mercury-kfx` never infers IDs or page numbers by string proximity.

## Format Subset and Limitations

- **Notebook KDF:** Supports SQLite b-tree records, overflow and index pages, KDF framing, `local_delta_fragments`, binary Ion, local symbols, and EID translation. Preserves section reading order and blank pages. Vector NMDL brushes (`0`, `1`, `5`, `6`, `7`) preserve thickness, grayscale density, and highlighter opacity (pencil grain is approximated). Only blank templates are supported; other templates, unrecognized layout types, and unsupported strokes raise fatal errors or damaged-page warnings.
- **Fixed-layout PDF (`annotated`):** Supports unprotected embedded PDFs in KFX raw resources, classic xref tables, and supported Flate xref/object streams. Preserves original text and objects via incremental PDF updates, writes ink as printable vector Stamp appearances, and accounts for page rotation. Any mapped stroke crossing visible page bounds fails with `PDF_INK_OUTSIDE_PAGE`. Hybrid xref tables, uncommon xref filters, and escaped dictionary names are unsupported.
- **Reflowable KFX (`book`, `summary`):** Supports modern section position maps, text story fragments, and JPEG / JPEG XR image resources. Maps all four annotation types via exact element offsets, places inline canvases before their anchor glyph, emits overlapping summary selections once in reading order, and preserves unmapped characters without fabricating PIDs. Legacy maps, conditional layouts, missing resources, unsupported image formats, and non-BMP characters fail explicitly. Full CSS/typography fidelity, complex graphical layouts, and original Kindle pagination are outside scope.
- **CJK font caveat:** Reflowable PDFs reference the standard non-embedded `STSong-Light` CJK font with a Unicode CMap. Text extraction and rendering succeeded in PyMuPDF, but actual display depends on target viewer font substitution on Windows and Android; if a viewer cannot render CJK glyphs, treat the export as unreadable.
- **JPEG and JPEG XR decoding:** JPEG streams embed directly. JPEG XR images invoke an external decoder supporting `-i <input.jxr> -o <output.bmp> -c 0` (24-bit BGR BMP). Lookup order: `MERCURY_JXR_DECODER`, sibling `mercury-jxr` (`mercury-jxr.exe` on Windows), or `JxrDecApp.exe` on Windows (`PATH`). Limits enforced in `src/raster.rs`: max `16,384 × 16,384` px and `32,000,000` total pixels, max `32 MiB` JXR input, max `100 MiB` BMP output, `60 s` process timeout, local temporary paths only, no network calls. Missing decoders return `KFX_JXR_DECODER_MISSING`.

## Attribution

The KDF/KFX container readers and notebook rendering logic were informed by [kfxlib](https://github.com/Jenyk/scribe-local-export/tree/28bc8d6c47522738e776b62db9cc51e57355d9bc/kfxlib) in `Jenyk/scribe-local-export`. No DRM or protected content is decrypted, and no Python library is required at runtime.
