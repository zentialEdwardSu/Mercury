# Mercury for Windows and Android

Mercury transfers files, folders, text, links and images between nearby devices. You can pair devices for regular use or invite someone to a temporary session. Both clients use a React interface inside Tauri 2. Windows keeps a tray process available for incoming offers. Android integrates with the system share sheet and a native background service.

## Windows quick start

Extract the ZIP on a Windows x64 machine with WebView2. Keep `Mercury.exe`, `peer_connection_windows.dll` and `vcruntime140.dll` together. Launch the executable directly or run the installer from PowerShell in the extracted directory.

```powershell
.\Install.ps1
```

The installer puts the app in `%LOCALAPPDATA%\Programs\Mercury` and adds a Start menu shortcut. Portable and installed copies share the same user data. Run only one at a time.

Closing the window leaves Mercury in the tray. Click its icon to reopen it. Exit from the tray before a manual installation or rollback. To restore an installed copy from its latest backup, run `.\Install.ps1 -Rollback` from an extracted ZIP. An incomplete backup stops the rollback.

## Xiaomi Share on Windows

Turn on **Settings → Xiaomi Share** to make this PC visible on a trusted IPv4 LAN. This setting is off by default. While enabled it stays active in the tray. Any compatible device on the LAN can see the advertised name and request a transfer. No Xiaomi login or Mercury installation on the phone is required.

1. Connect both devices to the same subnet and turn on Xiaomi Share on the HyperOS device. Keep the phone awake.
2. To send from Windows, choose one or more files on **Transfer** and select the recipient marked **Xiaomi Share**. Confirm receipt on the phone.
3. To receive on Windows, use the phone’s system share sheet and select this PC. Verify the sender and batch before accepting. The sender name is unverified. Mercury asks for every batch, even when a paired Mercury device has the same name.

The Windows receiver saves to the configured inbox and keeps existing files on name collisions. Choose a local folder on a drive that supports hard links, such as NTFS. Mercury processes one incoming Xiaomi Share batch at a time and can send concurrently. Select individual files. Folder transfers, pause, cancellation during transmission and automatic resume are unavailable for this protocol. If a send ends without final confirmation the draft stays intact. Check the other device for partial delivery before retrying.

When a request arrives, Mercury restores a minimized window or opens it from the tray. It creates a temporary directory in the inbox only after approval and removes it when the batch ends. You can leave Xiaomi Share enabled between transfers.

If discovery fails, check that LAN multicast is allowed, the network does not isolate clients, and Windows Firewall permits Mercury on the trusted network. Discovery uses mDNS over UDP 5353. Transfers negotiate additional UDP and TCP ports. The app does not change firewall rules. If a phone keeps waiting, enable diagnostic logging and try again. The log distinguishes receiver startup, a peer connection, and a request awaiting approval.

## Updates and language

Mercury checks the latest stable GitHub Release at startup and periodically while visible. A dot on the settings button indicates an available update. In **Settings → Updates**, turn off **Check automatically** for manual checks only. Review the English release notes and select **Download**. After verification, confirm installation or choose **Later**. Finish transfers and pairing before installing.

On Windows, **Install and restart** backs up the three binaries to a `backup-*` directory beside the running application. The updater waits for Mercury to exit, replaces those files in the same folder and restarts it. If replacement or launch fails it attempts to restore the backup. For manual recovery of a portable copy, close Mercury and copy all three binaries from the backup to the original folder.

On Android, allow Mercury to install apps from this source if prompted, return to Mercury, select **Install update** again and confirm in the system installer. The APK must have the same application ID and signing certificate and a higher version code. Mercury leaves the app and data intact on a mismatch.

The [shared updater](src-tauri/src/updater) accepts HTTPS downloads from the Mercury repository and GitHub asset hosts. It checks the size and SHA-256 digest against the same release's metadata and `SHA256SUMS.txt`. This trusts the release publisher. A replacement of both package and checksum cannot be detected by the checksum alone.

Choose the system language, English or Simplified Chinese under **Settings → Language**. The selection persists on this device. Interface labels and transfer history change immediately. Logs, exported reports and release notes are in English. Original filenames, device names and external error details are preserved.

## Send and receive

Open Mercury on both devices and choose how to connect from **Devices**.

* **Pair** creates a lasting relationship. Enter the six digits from the other device. Only paired devices can use **Accept automatically**, which you can change in device details.
* **Invite to a temporary session** uses the clock-and-plus button beside an online device. The other person accepts the invitation directly. Check that the intended device is nearby and its name matches. Names can be imitated. This flow has no numeric identity check and grants no lasting trust. For a first contact that needs an identity check, use pairing.

A temporary session requires a separate decision for **every batch in both directions**, including when a paired device normally accepts automatically. On Android the foreground service keeps the session available in the background. Allow notifications to see the active session and pending requests. Open device details and select **End session** to disconnect. Losing the connection ends the session immediately. Neither device can resume it. Saved files and transfer history remain available.

### Prepare a transfer

1. On **Transfer**, choose files or use the round clipboard button. To send a folder, use the arrow beside **Choose files** or **Add files** and select **Send folder**, or press **Ctrl+Shift+O**. Windows also accepts file and folder drops. Android accepts system shares from other apps.
2. Select the filename or count to check the draft and remove unwanted items. Windows uses the original paths, so reselect anything you change or move. Android stages private copies.
3. Select an online paired device or an active temporary session to send. The recipient reviews the batch unless automatic acceptance applies.

Use **Ctrl+V** on Windows or paste into the text field on Android. Review text, a link or an image, then choose **Add to transfer**. Pasting alone does not send anything. Mercury reads the clipboard only on a paste event. Text and links arrive as UTF-8 text files. Pasted images arrive as PNG files. The recipient decides when to open or copy them.

Windows saves to `Downloads\Mercury` by default. Choose a different destination in settings for future transfers. Android saves ordinary files under `Download/Mercury`. For a folder, Mercury recreates the directory hierarchy, including empty subfolders. On Android, use the system folder picker to grant access to a destination the first time you receive a folder. Mercury reuses the granted location while access remains valid. Choosing a source folder for sending is a separate action.

### Find a device

If the computer uses Ethernet and the phone is off the local network, leave Wi-Fi on in Windows for Wi-Fi Direct. You can stay disconnected from the router. If Mercury reports that Wi-Fi is off, turn it on in Windows and select the device again.

With Bluetooth enabled, Windows keeps scanning and advertising when Wi-Fi is off, including when Ethernet is disconnected. A visible device can still require Wi-Fi Direct to transfer files.

**Forget device** keeps the pairing until both devices confirm removal over an authenticated connection. **Unpairing pending** persists across restarts and pauses file transfers with that device. Open an updated version of Mercury on both devices and keep a usable LAN or Wi-Fi Direct route available. Discovery retries the request, or you can tap **Retry now**. For a Scribe using Bluetooth discovery alone, select the phone or PC from the Scribe. Previously received files stay in place.

### Manage concurrent tasks

You can send and receive at the same time and transfer to several devices. Tasks that need the same direction on the same connection wait their turn. A new direct connection also queues if switching networks would interrupt another transfer.

The panel appears below the window controls on Windows and at the top on Android. Each row shows the current filename, direction, status light and progress across the entire batch. Green means transferring, blue means awaiting confirmation, amber means waiting or paused, and brick red indicates an error. Select a row for the file count and available pause, resume, retry and cancel controls. Use the chevron to shrink the panel to the right. The direction arrow then carries the status color and a percentage replaces the bar. Scroll vertically when a fifth row peeks into view.

A full bar still leaves verification, saving and the receipt to finish. The **Transfer** page shows the first completed batch and appends later results to a gallery. Choose a batch, then a file within that batch. A partially delivered batch waits for the retry outcome before showing its saved items. **Done** closes just the selected batch. Use the arrows, drag or scroll on Windows, or swipe horizontally on Android to move between completed tasks. If files are already queued, **Back to draft** keeps the results available.

For received items, **Open**, **Show in folder** and **Add to clipboard** close the selected result after the operation succeeds. Windows opens supported document, media and archive formats. For other types, inspect the containing folder. Clipboard actions are available for UTF-8 text, links and supported images. You can also right-click a received entry in **History** on Windows or long-press it on Android to copy its contents. Android can share received files from history. Older records load as you scroll. Clearing the history keeps the files.

### Interrupted transfers

Mercury watches the network used by the active session. Windows rechecks the bound interface and address after IP Helper notifications. Android uses the SDK's network callbacks and checks Wi-Fi Direct group membership. A change on an unrelated network does not end the transfer. When no disconnect notification arrives, 30 seconds without inbound activity during streaming triggers the keepalive fallback.

Keep both apps running after a paired transfer is interrupted. Mercury retains resumable state for up to five minutes. Exiting the app discards it. On a local network the sender tries to reconnect automatically up to three times. After a direct connection is lost, Mercury attempts to restore the previous network. Select the failed task and use **Retry** while its checkpoint is available. A receiver may need to approve the interrupted file and the remaining files again. **Cancel** stops retries.

When a transfer is still making progress, there is no total time limit. A stalled data operation normally times out after 60 seconds. If automatic recovery stops, check the inbox before manually sending the remaining queue, especially if the last file had reached 100%.

### Diagnostic logs

Open **Settings** and enable **Record diagnostics** before reproducing a problem. Both clients default to off. The native worker keeps the latest 500 events locally, including the selected route, transfer phases, disconnect reason, retries and cleanup. **View log** shows the newest event first. **Issues only** filters the view to warnings and errors. Task numbers are local to one installation. Compare elapsed milliseconds within one task, since device clocks may differ.

Choose **Export logs** and select a location in the system save dialog. The ZIP includes a readable UTC timeline (`report.txt`), structured events in chronological order (`events.jsonl`) and app version, OS family, architecture and export metadata (`environment.json`). An export always includes the full retained log, even with the filter on or recording paused. Schema 2 keeps event labels separate from the original error text, debug representation, source chain and available OS or peer codes. Connection events include discovery paths, wireless roles and Android radio state. Raw errors can include identifying information.

Pausing keeps existing entries. **Clear log** requires confirmation and clears the in-app log independently of file history or any exported copies.

## Client architecture

Both Tauri targets run the same [Rust model](src-tauri/src/host.rs) and [worker](src-tauri/src/worker.rs). The peer-connection SDK discovers and connects devices. The worker applies user decisions and drives [mercury-core](../core/README.md) for each authenticated connection. Draft snapshots expose only opaque IDs and display metadata. Clipboard previews stay in the editor until you add the content. Native code resolves receipt IDs to saved paths or Android content URIs and checks the saved item before opening, copying or deleting it.

The worker separates [retry and cleanup](src-tauri/src/worker/lifecycle.rs), [connection setup](src-tauri/src/worker/connection.rs) and the [active exchange](src-tauri/src/worker/exchange.rs). Each phase comes from the current machine state. A `mercury-change` event signals a new snapshot revision. The [WebView](src/client.ts) subscribes before its first read, coalesces notifications, refreshes on visibility changes and drops older replies. A distinct completion ID lets the UI display a fast transfer even if no intermediate update was rendered.

The [snapshot contract](src/model.ts) provides a draft, a list of `tasks`, a list of `completions` and the next prompt. A [scheduler](src-tauri/src/tasks.rs) keeps each selection, retry, pause state and set of receipts with its job. [Connection handoff](src-tauri/src/worker/parallel.rs) lets discovery continue while independent send and receive operations use a live connection. The [task panel](src/TaskPanel.tsx) and [gallery](src/Gallery.tsx) target operations, prompts and receipts by ID, so a late response cannot dismiss a newer result.

Subscription and background synchronization requests have a five-second deadline and three retries after 150 ms, 500 ms and 1.5 s. Returning to the foreground or dismissing a synchronization error restarts synchronization. A healthy subscription runs without periodic reads.

Android uses the Tauri dialog and filesystem plugins for document selection and streaming. [The Android adapter](src-tauri/src/android) stages files in private storage, verifies the copy written to MediaStore, then publishes it in Downloads. The [folder adapter](android-support/src/main/java/io/peerconnection/mercury/FolderTransfer.kt) uses the Android Storage Access Framework for user-selected directory trees. ShareHub 0.1.3 handles system shares. The [outbox](src-tauri/src/outbox.rs) claims its manifest on the Android UI thread and moves files into the queue without loading them into memory. Check the manifest layout when upgrading ShareHub.

Windows and Android keep settings, device preferences, pending removals, draft metadata, receipts and diagnostics in the profile's `mercury.sqlite`. The diagnostic log commits new events, their error chains, retention and sequence together. Android records pending MediaStore downloads and private outbox cleanup there as well. Payload files stay in their original storage. The SDK manages its binary identity and trust records separately.

## Build from source

Run these commands from the repository root with Python 3.11.4+, Node.js and Rust nightly. Cargo resolves the pinned [peer-connection SDK](https://github.com/zentialEdwardSu/peer-connection). [CMake](CMakeLists.txt) builds and tests its Windows DLL. Gradle consumes the Android bindings directly from that checkout.

| Target | Additional tools | Command |
| --- | --- | --- |
| Windows x64 | Visual Studio C++ x64 tools, CMake 3.24+, WebView2 | `python build.py windows` |
| Android | JDK, SDK 37, NDK 30.0.16248370, Rust targets `aarch64-linux-android` and `x86_64-linux-android` | `python build.py android --android-sdk $env:ANDROID_HOME` |

Both commands write **Mercury Dev** packages under `target/`. The local version is `0.0.1-dev`. The development app skips production update checks. Use the [release workflow](../docs/release.md) to build the official app.

| Resource | Mercury Dev | Mercury |
| --- | --- | --- |
| Windows executable | `Mercury-Dev.exe` | `Mercury.exe` |
| Windows installation under `%LOCALAPPDATA%` | `Programs\Mercury Dev` | `Programs\Mercury` |
| Windows profile under `%LOCALAPPDATA%` | `Mercury Dev` | `Mercury` |
| Android application ID | `io.peerconnection.mercury.dev` | `io.peerconnection.mercury` |
| Default folder in Downloads | `Mercury Dev` | `Mercury` |

On Windows, extract each ZIP into its own directory. Each copy of `Install.ps1` manages only its own installation, shortcut and backups. On Android the default build is a dual-ABI debug APK. Use `python build.py android --arm64` for an optimized ARM64 development APK. Both use the local debug key and version code 1. Set `MERCURY_DEBUG_KEYSTORE` to select a debug keystore. Keep the same key when replacing a development build.

Mercury targets Android 17 (API 37) and requests local network access through the SDK permission list on Android 17 or newer. If discovery only sees Bluetooth peers, check Nearby devices in system settings.

The Android build creates the SDK bindings AAR with `-Ppeer.android.skipNative=true`. It includes the platform classes and permissions. Cargo links `peer-platform-android` into `libmercury_lib.so` so SDK callbacks and Tauri use one runtime. [Android transport](src-tauri/src/android/transport.rs) captures the application context, opens `AndroidSdk` and transfers the LAN monitor to the connection task so discovery can reuse the radio. Kotlin clients outside Mercury can still use the standalone SDK AAR.

When updating the SDK, pin the same Git revision in `client/src-tauri/Cargo.toml`, `core/Cargo.toml` and `kindle/agent/Cargo.toml` and refresh both the root and client lockfiles.

From `client`, run `npm ci` and `npm test` with Chrome installed to exercise the UI against the simulated backend. To test the Windows backend, run the following from `client`.

```powershell
cargo +nightly test --manifest-path src-tauri/Cargo.toml --lib --release --features custom-protocol
```

To exercise the signed-out sender and receiver with real sockets, run the following test on a LAN with multicast enabled. It advertises a temporary test name and restricts the incoming link to localhost.

```powershell
cargo +nightly test --manifest-path src-tauri/Cargo.toml --lib signed_out_loopback -- --ignored
```

## Windows third-party notice

The Windows Xiaomi Share implementation uses [mi-connect-lite v0.3.1](https://github.com/CakeAL/mi-connect-lite/tree/v0.3.1).

```text
MIT License

Copyright (c) 2026 mi-connect-lite contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
