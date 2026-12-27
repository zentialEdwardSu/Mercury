# Mercury for Kindle Scribe

Mercury lets you exchange reading documents with a phone or PC and send handwritten notes as PDFs directly from the Scribe share sheet. The Kindle Package Manager (KPM) package targets Kindle Scribe 2024 running firmware 5.20.3.

[Transfer screen](../docs/kindle-transfer.png) · [Document browser](../docs/kindle-files.png) · [Pairing keypad](../docs/kindle-keyboard.png)

## Install from the Mercury KPM source

Use [KPM 0.2.4](https://github.com/KindleModding/KPM) for `kindlehf` on the Scribe. Run these commands in a Kindle terminal with internet access. Add the [Mercury repository](https://github.com/zentialEdwardSu/Mercury/releases/latest/download/manifest.v2.json) once. If another repository also supplies `mercury`, resolve the conflict before installing.

```sh
/var/local/kmc/bin/kpm add-repo https://github.com/zentialEdwardSu/Mercury/releases/latest/download/manifest.v2.json
/var/local/kmc/bin/kpm update
/var/local/kmc/bin/kpm install mercury
```

Open **Mercury** in the Kindle library or run `/var/local/kmc/bin/kpm launch mercury`.

## Language and updates

In **Settings → Language**, choose **System**, **English** or **简体中文**. The default follows the reader's locale. Chinese locales use Simplified Chinese and other locales use English. Mercury saves the preference and refreshes the interface and floating share button immediately. Diagnostics and release notes are in English.

To update, finish transfers and exports, disconnect, and tap **Settings → Check for updates**. The distribution build reads the latest KPM index and the tagged release's `CHANGELOG.md` over HTTPS. Read the notes, then choose **Install and restart**. Mercury checks the version and source again, refreshes the configured KPM indexes, and asks KPM to install the exact `mercury` package from the Mercury source. Other packages stay installed at their current versions. There is no background update check.

The updater requires `/usr/bin/curl`, `sha256sum`, the stock KPM 0.2.4 paths and `/var/local/kmc/kindlehf/lib/libkpm.so`. It refuses unknown versions, missing subscriptions, conflicting package IDs, unrecognized installations and packages with dependencies. The install hook checks the downloaded archive against the digest from the index before replacing the program. As with other KPM packages, only use sources you trust. KPM runs installation scripts, and a checksum from the same source is not a separate signature.

If installation fails, check the connection, source and available space. The upgrade hooks retain the previous application until the replacement is staged. Changed executables are backed up in `/pdata/.mercury.previous.*`. KPM can remove its own package registration before an installation fails. If the cover no longer launches, check `kpm list-repo`, confirm that the Mercury repository is the sole provider, then rerun the update and install commands above. Mercury never forces an uninstall. The matching uninstall hook preserves books, settings and pairings.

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
- **Private state** under `/pdata/mercury/` (mode `0700`) includes `runtime/` for SDK credentials, `mercury.sock` for IPC, `mercury.sqlite` for settings, local and remote names, automatic acceptance, pending removals, drafts and receipts, and a transient `share.json` handoff. The agent uses bundled SQLite for Mercury state. The system SQLite CLI reads native Kindle data.
- **Library entry and inbox:** `/mnt/us/documents/Mercury.sh` launches `/var/local/kmc/bin/kpm launch mercury`. Received files are stored in `/mnt/us/documents/Mercury`, and temporary export files stage under `/mnt/us/.mercury/`.

## Building for Kindle

On Windows or Linux, install Python 3.11.4+, Rust nightly with the `armv7-unknown-linux-musleabihf` target, LLVM (`clang`, `llvm-ar`, `ld.lld`), Zig 0.15.2 with its bundled libc headers and GNU `readelf`. Linux also needs a host C compiler for the GTK tests. Run the command from the repository root.

```sh
python build.py kindle
```

Cargo builds the agent and exporter. [Zig](build.zig) builds the GTK UI, share overlay and Bluetooth helper using the same SDK checkout as Cargo. Packaging includes the [pinned JPEG XR decoder](jxr/README.md), checks the ARMv7 hard-float ABI, library requirements, GTK symbols, artwork and KPM scripts, then writes `target/mercury-dev/mercury-dev_0.0.1_kindlehf.kpkg`. Only the [distribution build](../docs/release.md) sets `MERCURY_DISTRIBUTION=1` and produces `target/mercury/mercury_<version>_kindlehf.kpkg`.

### Local builds

Copy a local package to the Kindle and install it with an absolute file URI.

```sh
/var/local/kmc/bin/kpm install file:///tmp/mercury-dev_0.0.1_kindlehf.kpkg
/var/local/kmc/bin/kpm launch mercury-dev
```

**Mercury Dev** shows version `0.0.1-dev` and uses KPM version `[0, 0, 1]`. It has a separate library entry, program directory `/pdata/.mercury-dev`, state and IPC directory `/pdata/mercury-dev`, inbox `/mnt/us/documents/Mercury Dev` and export directory `/mnt/us/.mercury-dev`. Official updates are disabled. The floating share button defaults to off in Dev. Only one edition can own the share panel at a time. Disable the button in the other edition before enabling it.

KPM records a `file://` installation without a repository and skips it during repository upgrades. An official package installed from a local file can still use the in-app updater after the official repository has been added. A successful update associates the installation with that repository.

On Linux, run `python3 -m unittest discover -s tests -p test_kpm.py` to exercise both sets of hooks with temporary storage and mock processes. Set `MERCURY_KPM_STAGE=target/mercury-dev` to additionally check the local package's reproducibility. Use `MERCURY_DISTRIBUTION=1 MERCURY_KPM_STAGE=target/mercury` for the distribution package.
