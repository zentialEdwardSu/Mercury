# Mercury

Send files directly between Windows, Android and Kindle Scribe. Move a PDF from your laptop to your Scribe, share a batch of files with your phone, or export a handwritten notebook as a PDF and send it back to your computer.

![Mercury desktop transfer view](docs/950x692.png)

[Android](docs/390x844.png) · [Kindle Scribe](docs/kindle-transfer.png) · [Send queue](docs/expanded.png) · [Incoming batch](docs/receive.png)

## Supported devices

| Platform | Default inbox | Getting started |
| --- | --- | --- |
| Windows x64 | `Mercury` in the system Downloads folder | [Portable ZIP, installation and rollback](client/README.md) |
| Android | `Download/Mercury` | [APK builds and system sharing](client/README.md) |
| Kindle Scribe 2024, firmware 5.20.3 | `/mnt/us/documents/Mercury` | [KPM installation, standby and export](kindle/README.md) |

Windows and Android can exchange general files within local storage and operating system limits. Transfers to or from a Kindle require [supported reading documents](protocol/book-v1/README.md) between 1 byte and 1 GiB each. EPUB works between Windows and Android only.

## Your first transfer

Use [Mercury file protocol v3](protocol/README.md) on both devices. Update Windows, Android and Kindle together. The handshake rejects earlier versions.

1. Open Mercury on both devices and keep both apps visible for discovery. In **Devices**, select the other device and enter the six-digit code it displays.
2. Choose files, drag them into the Windows window or share them to Mercury from Android. Select the file count to review the queue. Removing an item leaves the original intact.
3. In **Transfer**, select the paired device. The recipient can accept or decline the entire batch. Mercury removes each item from the queue when the recipient confirms it was saved. If the connection drops, review the remaining items before retrying.

Mercury chooses a local connection automatically and asks before temporarily switching Wi-Fi networks. Automatic acceptance is off by default. You can enable it for individual paired devices. Permissions follow the authenticated identity even if you rename the device.

## Build from source

Start with Rust nightly. Cargo fetches the same pinned [peer-connection SDK](https://github.com/zentialEdwardSu/peer-connection/tree/5b866618807c617c98dfb56dc5c9725080f942e3) for Windows, Android and Kindle. Install the [client prerequisites](client/README.md) or the [Kindle cross-compilation tools](kindle/README.md#building-on-windows), then run the command for your target from the repository root in PowerShell.

```powershell
# Windows x64
./client/Build-Windows.ps1 -RefreshPeerSdk

# Android
./client/Build-Android.ps1 -AndroidSdk $env:ANDROID_HOME

# Kindle Scribe
python kindle/build-windows.py --zig zig
```

### Build all three packages on Windows

Install both sets of prerequisites above and use Python 3.11 or newer. Run the [release script](release.py) from the repository root with a three-part version.

```powershell
python release.py 1.1.12 --dry-run
python release.py 1.1.12
```

The script reads the Android SDK from `ANDROID_HOME` or `ANDROID_SDK_ROOT` and Zig from `ZIG` or `PATH`. You can also pass `--android-sdk` and `--zig`, or save machine-specific defaults in the ignored file `release.local.json` at the repository root.

```json
{
  "android_sdk": "C:/Android/Sdk",
  "zig": "C:/tools/zig/zig.exe"
}
```

After all builds pass, `dist/1.1.12/` contains the Windows x64 ZIP, Android ARM64 APK, Kindle HF KPM package, a combined ZIP and `SHA256SUMS.txt`. Android uses the optimized `-LocalArm64` build signed with the local debug key. Keep the same key for upgrades. The script verifies the executable version, APK version and signature, and Kindle manifest. It does not deploy or publish packages.

By default the script restores source versions after building. Add `--keep-version` to retain the application manifest and lockfile updates on success. To repeat a build without replacing previous packages, pass a new directory such as `--out dist/1.1.12-rebuild`. Run `python -m unittest discover -s tests` to test the release workflow without building the apps.

## Contributing

Start with the [transfer core](core/README.md) for session handling or the [file protocol](protocol/README.md) for interoperability. The [Kindle exporter](kindle/export/README.md) handles notebook and annotation rendering. Run `cargo +nightly test --locked -p demo-core` for core changes. For interface changes, run `npm ci` followed by `npm test` in `client` with Chrome installed.

## License & Attribution

Mercury is licensed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`). Third-party components retain their respective licenses.

The Rust implementation of the [Kindle export tool](kindle/export) references [kfxlib](https://github.com/Jenyk/scribe-local-export/tree/28bc8d6c47522738e776b62db9cc51e57355d9bc/kfxlib) from `Jenyk/scribe-local-export` for KDF/KFX format understanding and notebook rendering. The exporter runs without Python.
