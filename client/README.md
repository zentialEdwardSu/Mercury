# Mercury for Windows and Android

Mercury lets you send a batch of files to a nearby device and decide which paired devices may deliver files automatically. Both clients use a React interface inside Tauri 2. Windows keeps a tray process available for incoming offers. Android integrates with the system share sheet and a native background service.

## Windows quick start

Extract the ZIP on a Windows x64 machine with WebView2. Keep `Mercury.exe`, `peer_connection_windows.dll` and `vcruntime140.dll` together. Launch the executable directly or run the installer from PowerShell in the extracted directory.

```powershell
.\Install.ps1
```

The installer puts the app in `%LOCALAPPDATA%\Programs\Mercury` and adds a Start menu shortcut. Portable and installed copies share the same user data. Run only one at a time.

Closing the window leaves Mercury in the tray. Click its icon to reopen it. Before updating, exit Mercury from the tray menu. The installer backs up the previous executable and libraries. To restore them from the latest backup, run `.\Install.ps1 -Rollback`. An incomplete backup stops the rollback.

## Send and receive

1. Open Mercury on both devices. Select the other device in the device list and enter the six digits it displays.
2. Drag files into the Windows window or share them to Mercury on Android. Review the queue by selecting the file count. Windows keeps paths, so reselect any file you move or change. Android stages copies and may need time to calculate checksums.
3. Select an online paired device to send. The recipient accepts or rejects the batch.

If the computer uses Ethernet and the phone is off the local network, leave Wi-Fi on in Windows for Wi-Fi Direct. You can stay disconnected from the router. If Mercury reports that Wi-Fi is off, turn it on in Windows and select the device again.

With Bluetooth enabled, Windows keeps scanning and advertising when Wi-Fi is off, including when Ethernet is disconnected. A visible device can still require Wi-Fi Direct to transfer files.

**忘记设备** keeps the pairing until both devices confirm removal over an authenticated connection. **待解除配对** persists across restarts and pauses file transfers with that device. Open an updated version of Mercury on both devices and keep a usable LAN or Wi-Fi Direct route available. Discovery retries the request, or you can tap **立即重试**. For a Scribe using Bluetooth discovery alone, select the phone or PC from the Scribe. Previously received files stay in place.

The progress bar counts bytes. Even at 100%, the receiver still needs to verify and save the file, and the sender needs confirmation of that save. A batch success screen appears only after every item succeeds. If the transfer stops partway through, history still lists the files already delivered.

### Interrupted transfers

Mercury watches the network used by the active session. Windows rechecks the bound interface and address after IP Helper notifications. Android uses the SDK's network callbacks and checks Wi-Fi Direct group membership. A change on an unrelated network does not end the transfer. When no disconnect notification arrives, 30 seconds without inbound activity during streaming triggers the keepalive fallback.

On a local network, keep both apps running. If an accepted transfer loses its connection, the sender tries the same paired device up to three times. The receiver can keep one partial file or saved receipt for five minutes. Both devices need a build with resume support. You may be asked to approve the interrupted file and any remaining files again. Cancel stops automatic retries.

The sender keeps the original file count across retries. The receiver counts the files authorized on the current connection. A resumed file and the remaining batch can therefore appear as separate requests.

When a transfer is still making progress, there is no total time limit. A stalled data operation normally times out after 60 seconds. If automatic recovery stops, check the inbox before manually sending the remaining queue, especially if the last file had reached 100%.

Windows saves to `Downloads\Mercury` by default. Change the destination in settings for future transfers. You can open a file's folder from history or have Mercury open it once per received batch. Android saves to `Download/Mercury` and can share received files from history. Clearing history leaves the files in place.

### Diagnostic logs

Open **应用设置** and enable **记录诊断日志** before reproducing a problem. Both clients default to off. The native worker keeps the latest 500 events locally, including the selected route, transfer phases, disconnect reason, retries and cleanup. **查看日志** shows the newest event first. **仅看异常** filters the view to warnings and errors. Task numbers are local to one installation. Compare elapsed milliseconds within one task, since device clocks may differ.

Choose **导出日志包** and select a location in the system save dialog. The ZIP includes a readable UTC timeline (`report.txt`), structured events in chronological order (`events.jsonl`) and app version, OS family, architecture and export metadata (`environment.json`). An export always includes the full retained log, even with the filter on or recording paused. Schema 2 keeps event labels separate from the original error text, debug representation, source chain and available OS or peer codes. Connection events include discovery paths, wireless roles and Android radio state. Raw errors can include identifying information.

Pausing keeps existing entries. **清空日志** requires confirmation and clears the in-app log independently of file history or any exported copies.

## Client architecture

Both Tauri targets run the same [Rust model](src-tauri/src/host.rs) and [worker](src-tauri/src/worker.rs). The peer-connection SDK discovers and connects devices. The worker applies user decisions and drives [mercury-core](../core/README.md) for each authenticated connection. The WebView sees opaque IDs and display metadata.

The worker separates [retry and cleanup](src-tauri/src/worker/lifecycle.rs), [connection setup](src-tauri/src/worker/connection.rs) and the [active exchange](src-tauri/src/worker/exchange.rs). Each phase comes from the current machine state. A `mercury-change` event signals a new snapshot revision. The [WebView](src/client.ts) subscribes before its first read, coalesces notifications, refreshes on visibility changes and drops older replies. A distinct completion ID lets the UI display a fast transfer even if no intermediate update was rendered.

The [snapshot contract](src/model.ts) exposes one `transfer` view at a time. A running operation carries its ID, stage, optional active file and cancellation permission. A completed operation carries a receipt that remains visible alongside warnings or other queued files. An idle snapshot shows the draft. Cancel, prompt response and receipt dismissal each target their own ID. The host ignores stale cancellations and receipt dismissals. Diagnostics use the same completion transition as the UI.

Subscription and background synchronization requests have a five-second deadline and three retries after 150 ms, 500 ms and 1.5 s. Returning to the foreground or dismissing a synchronization error restarts synchronization. A healthy subscription runs without periodic reads. The progress timer only formats speed and elapsed time during streaming.

Android uses the Tauri dialog and filesystem plugins for document selection and streaming. [The Android adapter](src-tauri/src/android) stages files in private storage, verifies the copy written to MediaStore, then publishes it in Downloads. ShareHub 0.1.3 handles system shares. The [outbox](src-tauri/src/outbox.rs) claims its manifest on the Android UI thread and moves files into the queue without loading them into memory. Check the manifest layout when upgrading ShareHub.

Windows and Android keep settings, device preferences, pending removals, draft metadata, receipts and diagnostics in the profile's `mercury.sqlite`. The diagnostic log commits new events, their error chains, retention and sequence together. Android records pending MediaStore downloads and private outbox cleanup there as well. Payload files stay in their original storage. The SDK manages its binary identity and trust records separately.

Version 1.1.14 starts with fresh application metadata. It does not import previous settings, requests or history. Existing received files remain in place. Android can rediscover completed copies in the private outbox. ShareHub manifests are temporary handoffs, and diagnostic exports still use JSON for interoperability.

## Build from source

Run these commands from the repository root with Python 3.11.4+, Node.js and Rust nightly. Cargo resolves the pinned [peer-connection SDK](https://github.com/zentialEdwardSu/peer-connection). [CMake](CMakeLists.txt) builds and tests its Windows DLL. Gradle consumes the Android bindings directly from that checkout.

| Target | Additional tools | Command |
| --- | --- | --- |
| Windows x64 | Visual Studio C++ x64 tools, CMake 3.24+, WebView2 | `python build.py windows` |
| Android | JDK, SDK 37, NDK 30.0.16248370, Rust targets `aarch64-linux-android` and `x86_64-linux-android` | `python build.py android --android-sdk $env:ANDROID_HOME` |

The Windows ZIP is written to `target/`. The Android build prints the path to a dual-ABI debug APK by default. Use `python build.py android --arm64` for an optimized ARM64 APK signed with the local debug key. Set `MERCURY_DEBUG_KEYSTORE` to select a debug keystore. Keep the same key for updates.

Android uses the application ID `io.peerconnection.mercury`. Windows keeps private state in `%LOCALAPPDATA%\Mercury`. A new application ID or profile directory starts with fresh settings and pairings.

Mercury targets Android 17 (API 37) and requests local network access through the SDK permission list on Android 17 or newer. If discovery only sees Bluetooth peers, check Nearby devices in system settings.

The Android build creates the SDK bindings AAR with `-Ppeer.android.skipNative=true`. It includes the platform classes and permissions. Cargo links `peer-platform-android` into `libmercury_lib.so` so SDK callbacks and Tauri use one runtime. [Android transport](src-tauri/src/android/transport.rs) captures the application context, opens `AndroidSdk` and keeps the routes guard through discovery and connection cleanup. Kotlin clients outside Mercury can still use the standalone SDK AAR.

When updating the SDK, pin the same Git revision in `client/src-tauri/Cargo.toml`, `core/Cargo.toml` and `kindle/agent/Cargo.toml` and refresh both the root and client lockfiles.

Run `npm ci` and `npm test` with Chrome installed to exercise the UI against the simulated backend. To test the Windows backend, run the following from `client`.

```powershell
cargo +nightly test --manifest-path src-tauri/Cargo.toml --lib --release --features custom-protocol
```
