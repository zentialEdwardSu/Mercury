# Mercury for Kindle Scribe

Mercury lets you exchange reading documents with a phone or PC and send handwritten notes as PDFs directly from the Scribe share sheet. The Kindle Package Manager (KPM) package targets Kindle Scribe 2024 running firmware 5.20.3.

[Transfer screen](../docs/kindle-transfer.png) · [Document browser](../docs/kindle-files.png) · [Pairing keypad](../docs/kindle-keyboard.png)

## Send and receive documents

Open Mercury from the library and pair with a phone or PC using the six-digit code. Tap the input field to reopen the system keyboard. Swipe left or right to turn pages and pull down to refresh.

Choose documents from `/mnt/us/documents`, tap the queued count to review up to 64 items, then select an online paired device. **Received Files** shows reading documents at the top level of `/mnt/us/documents/Mercury`, including files copied there manually. Select a document and confirm deletion to remove it. Clearing history leaves the documents in place.

Expand a paired device to connect, allow automatic receipt or forget it. Confirm forgetting within eight seconds. Previously received documents stay on the Kindle.

## Export a notebook or annotations

Open the Kindle share sheet and tap the floating Mercury button. Choose a paired device. The [PDF exporter](export/README.md) can send a whole notebook, a PDF with ink overlays, or a reflowable book with annotations as a full document or excerpts.

Mercury prepares the PDF locally. If it encounters damaged strokes or cannot place annotations, review the warning before sending. It then looks for the selected device for up to 30 seconds. Cancellation, a changed source or an unavailable recipient causes Mercury to discard the temporary PDF.

Turning off **Note export** hides the button and stops conversion after confirmation. A PDF already being sent continues. Re-enabling export restores the prior button preference.

## Background discovery

Closing the window leaves the agent running. The sidebar controls Wi-Fi and Bluetooth standby independently for paired devices. Switching both off releases discovery resources once approved transfers finish. These settings leave the system radios unchanged. New devices can discover your Scribe only while Mercury is open.

## Components and On-Device Layout

- **Executables and assets (`/pdata/.mercury/`):** `mercury-agent` (persistent Rust daemon), `mercury-ui` (GTK 2 C client), `mercury-ble` (BLE helper built from `peer-connection`), `mercury-kfx` (offline PDF exporter), `mercury-jxr` (static JPEG XR decoder), `mercury-share` (floating X11/GTK 2 share overlay), `icon.png`, and third-party notices (`LICENSE.jxrlib`, `LICENSE.musl`, `LICENSE.zig`).
- **Private state (`/pdata/mercury/`, mode `0700`):** `runtime/` (peer keys), `mercury.sock` (`AF_UNIX`/`SOCK_SEQPACKET` IPC), `mercury.sqlite` (preferences, auto-receive, history, saved-file metadata), `outbox.json`, `remote-names.json`, `local-name`, and transient `share.json` handoffs.
- **Library entry and inbox:** `/mnt/us/documents/Mercury.sh` launches `/var/local/kmc/bin/kpm launch mercury`. Received files are stored in `/mnt/us/documents/Mercury`, and temporary export files stage under `/mnt/us/.mercury/`.

## Building on Windows

Prerequisites: Rust nightly with target `armv7-unknown-linux-musleabihf`, LLVM/Clang (`clang`, `llvm-ar`, `rust-lld`), Zig `0.15.2`, `readelf` or `llvm-readelf`, and Python 3. Cargo fetches the pinned `peer-connection` SDK from GitHub on first build.

From the repository root in PowerShell (append `--offline` when Cargo dependencies are already cached):

```powershell
python kindle/build-windows.py --zig zig
```

The script builds the client and bundles the prebuilt JPEG XR helper, verifies ELF32 ARMv7 hard-float ABI and GLIBC/static constraints, checks the cover image and shell scripts, and writes a deterministic `mercury_1.1.9_kindlehf.kpkg` archive to `target/mercury/`.

## Installation, Upgrades, and Migration

Install the built `.kpkg` via KPM, then launch Mercury from the Kindle library cover or run `kpm launch mercury`.

- **KPM 0.2.4 upgrade workaround:** Installing a local `.kpkg` over an existing install on KPM 0.2.4 may fail dependency resolution. Wait for active transfers to finish, back up `/pdata/mercury`, uninstall `mercury` via KPM, and install the new package. The uninstall script removes only executables and preserves `/pdata/mercury` and `/mnt/us/documents/Mercury`. On upgrades, `install.sh` retains previous executables in `/pdata/.mercury.previous.*`.
- **First-time migration from `peer-transfer-demo`:** Wait for transfers and exports to finish, close Mercury, back up `/pdata/peer-transfer-demo`, uninstall `peer-transfer-demo` via KPM, and install `mercury`. If `/pdata/mercury` does not yet exist, `install.sh` verifies the old daemon is stopped and moves `/pdata/peer-transfer-demo` intact to `/pdata/mercury` without merging or overwriting an existing Mercury profile. Legacy shortcuts and owned `ks-share` overlays are cleaned up safely while leaving stock firmware and books untouched.

## Related Documentation

- [Local IPC v1 specification](agent/IPC.md)
- [KDF/KFX PDF exporter (`mercury-kfx`)](export/README.md)
- [JPEG XR static ARMv7 decoder (`mercury-jxr`) and third-party licenses](jxr/README.md)
