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
3. Select an online paired device to send. The recipient accepts or rejects the batch. If interrupted, check the remaining queue before retrying.

Windows saves to `Downloads\Mercury` by default. Change the destination in settings for future transfers. You can open a file's folder from history or have Mercury open it once per received batch. Android saves to `Download/Mercury` and can share received files from history. Clearing history leaves the files in place.

## Client architecture

Both Tauri targets run the same [Rust model](src-tauri/src/host.rs) and [worker](src-tauri/src/worker.rs). The peer-connection SDK discovers and connects devices. The worker applies user decisions and drives [demo-core](../core/README.md) for each authenticated connection. The WebView sees opaque IDs and display metadata.

Android uses the Tauri dialog and filesystem plugins for document selection and streaming. [The Android adapter](src-tauri/src/android) stages files in private storage, verifies the copy written to MediaStore, then publishes it in Downloads. ShareHub 0.1.3 handles system shares. The [outbox](src-tauri/src/outbox.rs) claims its manifest on the Android UI thread and moves files into the queue without loading them into memory. Check the manifest layout when upgrading ShareHub.

On first launch after an upgrade, Rust imports legacy Android device settings and SQLite history. The existing outbox directory and SDK identity remain in place. The migration marker prevents cleared history from reappearing.

## Build from source

Run these commands from the repository's `client` directory. Install Node.js and Rust nightly first. Cargo fetches the pinned [peer-connection SDK](https://github.com/zentialEdwardSu/peer-connection) from GitHub on the first build. The build scripts locate that same checkout through Cargo metadata to build the Windows DLL and Android bindings. Use `-RefreshPeerSdk` to rebuild the native dependencies.

| Target | Additional tools | PowerShell command |
| --- | --- | --- |
| Windows x64 | Visual Studio C++ x64 tools, CMake, WebView2 | `.\Build-Windows.ps1 -RefreshPeerSdk` |
| Android | JDK, SDK 37, NDK 30.0.16248370, Rust targets `aarch64-linux-android` and `x86_64-linux-android` | `.\Build-Android.ps1 -AndroidSdk $env:ANDROID_HOME` |

The Windows ZIP is created under the repository's `target` directory. Android builds a dual-ABI debug APK by default and prints its path. Use `-LocalArm64` for an optimized ARM64 build signed with the local debug key. Keep the same key for upgrades. Uninstalling to resolve a signature mismatch can erase your data.

Mercury targets Android 17 (API 37) and requests local network access through the SDK permission list on Android 17 or newer. If discovery only sees Bluetooth peers, check Nearby devices in system settings.

The Android build creates the SDK bindings AAR with `-Ppeer.android.skipNative=true`. It includes the platform classes and permissions. Cargo links `peer-platform-android` into `libmercury_lib.so` so SDK callbacks and Tauri use one runtime. [Android transport](src-tauri/src/android/transport.rs) captures the application context, opens `AndroidSdk` and keeps the routes guard through discovery and connection cleanup. Kotlin clients outside Mercury can still use the standalone SDK AAR.

When updating the SDK, pin the same Git revision in `client/src-tauri/Cargo.toml`, `core/Cargo.toml` and `kindle/agent/Cargo.toml` and refresh both the root and client lockfiles.

Run `npm ci` and `npm test` with Chrome installed to exercise the UI against the simulated backend. To test the Windows backend, run the following from `client`.

```powershell
cargo +nightly test --manifest-path src-tauri/Cargo.toml --lib --release --features custom-protocol
```
