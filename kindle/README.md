# Mercury for Kindle Scribe

Mercury lets you exchange reading documents with a phone or PC and send handwritten notes as PDFs directly from the Scribe share sheet. The Kindle Package Manager (KPM) package targets Kindle Scribe 2024 running firmware 5.20.3.

[Transfer screen](../docs/kindle-transfer.png) · [Document browser](../docs/kindle-files.png) · [Pairing keypad](../docs/kindle-keyboard.png)

## Send and receive documents

Open Mercury from the library and pair with a phone or PC using the six-digit code. Tap the input field to reopen the system keyboard. Swipe left or right to turn pages and pull down to refresh.

Turn on Bluetooth and Wi-Fi and open Mercury on both devices. The Scribe can discover nearby phones and PCs without joining a Wi-Fi network. If a Bluetooth advertisement omits the device name, look for **附近设备** followed by a short code. The Scribe scans for Bluetooth advertisements and does not broadcast its own.

With no access point, select a device offering Wi-Fi Direct. **可直连** identifies a paired device with that capability. Devices marked **仅局域网** need a shared LAN. After authentication the phone or PC creates the group and the Scribe joins on `p2p0`. Only the route to the group owner uses this temporary interface. Mercury leaves the system Wi-Fi settings alone and releases the interface at the end of the session.

When the Scribe already has Wi-Fi, Mercury prefers the LAN and supervises the existing connection during a Direct handoff. If the system joins an access point during a standalone transfer, the current group is released. Refresh the device list and retry once the network settles.

Choose documents from `/mnt/us/documents`, tap the queued count to review up to 64 items, then select an online paired device. **Received Files** shows reading documents at the top level of `/mnt/us/documents/Mercury`, including files copied there manually. Select a document and confirm deletion to remove it. Clearing history leaves the documents in place.

Expand a paired device to connect, allow automatic receipt or forget it. Confirm forgetting within eight seconds. **待解除配对** pauses transfers while Mercury waits for the other device. Keep both apps updated and open. Mercury retains the pairing across restarts until the two devices exchange authenticated confirmations. Tap **立即重试** to retry immediately. Previously received documents stay on the Kindle.

When a phone initiates a new pairing over the LAN, tap its **请求配对** row on the Scribe to accept and display the code. With Bluetooth discovery alone, start from the Scribe.

## Export a notebook or annotations

Open the Kindle share sheet and tap the floating Mercury button. Choose a paired device. The [PDF exporter](export/README.md) sends all pages by default. For a notebook or a fixed-layout PDF, tap **选择页面** to open the three-column preview.

Tap a page to select it. Tap **选择** to keep your existing picks as you tap more pages. Tap **选择** again to return to single selection. Switching modes preserves your picks. Tap a selected page again to remove it. **全选** selects the entire document. Swipe up to advance or down to go back. The page range appears at the bottom.

Tap **返回** to discard edits or **确定** to apply the selection and return to the share screen. Review the selection and tap **发送所选 … 页** to send the PDF in original page order.

Previews are generated locally, nine at a time. You can still select by page number if a thumbnail is unavailable. Standalone PDFs include their embedded annotations. For fixed-layout KFX with linked handwriting, Mercury overlays ink on the corresponding original pages. Reflowable books keep their full-document and annotation-summary options.

Mercury prepares the PDF locally. If it encounters damaged strokes or cannot place annotations, review the warning before sending. It then looks for the selected device for up to 30 seconds. Cancellation, a changed source or an unavailable recipient causes Mercury to discard the temporary PDF.

Each source inspection has a 30-second deadline. Conversion can run for up to 30 minutes. The agent reads the converter's report and diagnostics concurrently and wakes on completion, cancellation or timeout. A warning applies only to the export that produced it.

Turning off **Note export** hides the button and stops conversion after confirmation. A PDF already being sent continues. Re-enabling export restores the prior button preference.

## Background discovery

Closing the window leaves the agent running. The sidebar controls Wi-Fi and Bluetooth standby independently for paired devices. Switching both off releases discovery resources once approved transfers finish. These settings leave the system radios unchanged. New devices can discover your Scribe only while Mercury is open.

The agent owns pairing, discovery, transfer state and the power lease across an approved batch. Reopening the GTK window replays the active phase, including gaps between files. The UI sends the operation ID from the agent when cancelling a task. Deploy the updated agent and GTK client together. See the [IPC contract](agent/IPC.md) for event fields.

## Components and On-Device Layout

- **Executables and assets (`/pdata/.mercury/`):** `mercury-agent` (persistent Rust daemon), `mercury-ui` (GTK 2 C client), `mercury-ble` (BLE helper built from `peer-connection`), `mercury-kfx` (offline PDF exporter), `mercury-jxr` (static JPEG XR decoder), `mercury-share` (floating X11/GTK 2 share overlay), `icon.png`, and third-party notices (`LICENSE.jxrlib`, `LICENSE.musl`, `LICENSE.zig`).
- **Private state** under `/pdata/mercury/` (mode `0700`) includes `runtime/` for SDK credentials, `mercury.sock` for IPC, `mercury.sqlite` for settings, local and remote names, automatic acceptance, pending removals, drafts and receipts, and a transient `share.json` handoff. The agent uses bundled SQLite for Mercury state. The system SQLite CLI reads native Kindle data. Version 1.1.14 does not import previous app metadata or remove books.
- **Library entry and inbox:** `/mnt/us/documents/Mercury.sh` launches `/var/local/kmc/bin/kpm launch mercury`. Received files are stored in `/mnt/us/documents/Mercury`, and temporary export files stage under `/mnt/us/.mercury/`.

## Building on Windows

Prerequisites: Git, Rust nightly with target `armv7-unknown-linux-musleabihf`, LLVM/Clang (`clang`, `llvm-ar`, `rust-lld`), Zig `0.15.2`, `readelf` or `llvm-readelf`, and Python 3.

Cargo fetches the pinned [peer-connection SDK](https://github.com/zentialEdwardSu/peer-connection/tree/5b866618807c617c98dfb56dc5c9725080f942e3) on the first build. It includes the standalone Wi-Fi Direct driver. The build scripts use the same checkout for the native Bluetooth helper.

From the repository root in PowerShell (append `--offline` when Cargo dependencies are already cached):

```powershell
python kindle/build-windows.py --zig zig
```

The script builds the client and bundles the prebuilt JPEG XR helper, verifies ELF32 ARMv7 hard-float ABI and GLIBC/static constraints, checks the cover image and shell scripts, and writes a deterministic `mercury_<version>_kindlehf.kpkg` archive to `target/mercury/`. For a coordinated Windows, Android and Kindle release, use the [three-platform build](../README.md#build-all-three-packages-on-windows).

## Installation, Upgrades, and Migration

Copy the built `.kpkg` to the Kindle. For a local installation on KPM 0.2.4, pass the absolute path as a `file://` URI. A plain path can trigger an artifact lookup error. For example, with the package in `/tmp`, run the following on the Kindle.

```sh
/var/local/kmc/bin/kpm install file:///tmp/mercury_1.1.11_kindlehf.kpkg
```

Launch Mercury from the Kindle library cover or run `/var/local/kmc/bin/kpm launch mercury`.

- **KPM 0.2.4 upgrade workaround:** Installing a local `.kpkg` over an existing install on KPM 0.2.4 may fail dependency resolution. Wait for active transfers to finish, back up `/pdata/mercury`, uninstall `mercury` via KPM, and install the new package. The uninstall script removes only executables and preserves `/pdata/mercury` and `/mnt/us/documents/Mercury`. On upgrades, `install.sh` retains previous executables in `/pdata/.mercury.previous.*`.
- **First-time migration from `peer-transfer-demo`:** Wait for transfers and exports to finish, close Mercury, back up `/pdata/peer-transfer-demo`, uninstall `peer-transfer-demo` via KPM, and install `mercury`. If `/pdata/mercury` does not yet exist, `install.sh` verifies the old daemon is stopped and moves `/pdata/peer-transfer-demo` intact to `/pdata/mercury` without merging or overwriting an existing Mercury profile. Legacy shortcuts and owned `ks-share` overlays are cleaned up safely while leaving stock firmware and books untouched.

## Related Documentation

- [Local IPC v1 specification](agent/IPC.md)
- [KDF/KFX PDF exporter (`mercury-kfx`)](export/README.md)
- [JPEG XR static ARMv7 decoder (`mercury-jxr`) and third-party licenses](jxr/README.md)
