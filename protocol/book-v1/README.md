# Kindle Document Policy for Mercury v2

The `book-v1` directory name is historical and identifies the shared fixture corpus (`vectors.json` and generated `.bin` samples). Wire framing and limits are governed by [Mercury File Protocol v2](../README.md).

## Kindle Route Container Checks

On any route involving a Kindle (`platform: "kindle"`), both endpoints require a regular, non-empty file of `1` byte through `1,073,741,824` bytes (`1 GiB`) inclusive, check the lowercase extension against `kind`, and verify the container structure before publication (implemented in [core/src/book.rs](../../core/src/book.rs) and `BookFormat.kt`):

| Extension (`kind`) | Container Checks |
| --- | --- |
| `pdf` | `%PDF-1.[0-7]` or `%PDF-2.0` header; trailing `startxref`, valid byte offset `< file_size`, and `%%EOF` |
| `txt` | No NUL byte in the 78-byte prefix, or a UTF-16 LE/BE BOM (`FF FE` / `FE FF`) |
| `kfx`, `yj` | `CONT` header signature |
| `kdf` | `SQLite format 3\0` header signature |
| `azw1`, `tpz` | `TPZ0` header signature |
| `mobi`, `prc`, `azw`, `azw3`, `azw4`, `azw8`, `pobi` | `BOOKMOBI` signature at offset 60, valid PalmDB record table order, unencrypted MOBI header (`version 6` for `.mobi`, `8` for `.azw3`, `6` or `8` for others), no DRM flag/EXTH 121, and no hybrid KF8 `BOUNDARY` record |

EPUB is permitted only on general-purpose routes (`Windows <-> Android`), where `kind` is `"file"`. `vectors.json` retains historical EPUB and legacy fixture entries; route-specific expectations are enforced in Rust (`demo-core`) and Kotlin (`BookFormat`) tests. Passing container checks does not guarantee that stock Kindle firmware can render a specific title.

## Filename Validation

Both general and Kindle routes enforce single-component basename rules across the raw string, NFC, and NFKC forms:

- Length: `1` to `180` UTF-8 bytes.
- Rejected characters and forms: leading or trailing whitespace, leading or trailing `.`, path separators or Windows reserved punctuation (`\/:*?"<>|`, `\u2215`, `\u2044`), control/format/invisible characters, non-ASCII whitespace, and Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM1`–`COM9`, `LPT1`–`LPT9`).
- Kindle-route secondary suffixes: rejects embedded dangerous or misleading suffixes before the final extension (such as `x.sh.pdf`, `.exe`, `.bat`, `.cmd`, `.ps1`, `.apk`, `.bin`, `.txt`, `.kfx`, `.zip`, `.js`, `.vbs`, `.com`, `.scr`, `.msi`, `.lnk`, `.jar`, `.html`, `.htm`, `.kpkg`, `.pdf`, `.epub`, `.mobi`, `.azw3`).

Error codes returned on failure:

- `unsafe_name` — basename validation failure or symlink/reparse point on storage path
- `unsupported_file_type` — disallowed extension, dangerous secondary suffix, empty file on Kindle route, or failed container check
- `too_large` — exceeds `1 GiB` (Kindle route) or `2^63 - 1` bytes (general route)

## Staging and Publication

Files are written only into the local inbox using the NFC-normalized basename (with canonical lowercase extension on Kindle routes). Existing files are never overwritten:

- **Windows:** Requires `size + 8 MiB` free space, stages to `.peer-*.part`, verifies length and SHA-256, syncs, and publishes via no-clobber rename (`name (1).ext`, up to `9999`).
- **Android:** Requires `2 * size + 8 MiB` scratch space plus `size + 8 MiB` external storage, stages in app-private storage, reserves an `IS_PENDING=1` MediaStore row under `Download/Mercury`, copies and re-verifies SHA-256, and publishes with `IS_PENDING=0` (MediaStore resolves collisions).
- **Kindle:** Requires `2 * size + 8 MiB` free space on the same filesystem, verifies a private `.part` file, opens the final filename exclusively (`O_CREAT | O_EXCL | O_NOFOLLOW`, appending ` (1)`..` (9999)` on collision), copies and re-hashes bytes, calls `fsync` and checks `close()`, then unlinks `.part`. Because the destination file is created before copying finishes, the final filename can appear during the copy and a sudden power loss can leave a partial file.

## Security Boundary

These checks inspect container framing only. They do not parse every PDF object, inflate ZIP archives, interpret ebook markup, or guarantee safe rendering in a reader. Accept documents only from trusted peers.
