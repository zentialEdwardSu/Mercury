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

Windows and Android can exchange general files within local storage and operating system limits. Transfers to or from a Kindle require [supported reading documents](protocol/kindle-documents.md) between 1 byte and 1 GiB each. EPUB works between Windows and Android only.

## Updates and language

Download a matching build from [Mercury Releases](https://github.com/zentialEdwardSu/Mercury/releases/latest). All three platforms share a release number and the same English release notes.

- **Windows x64 and Android ARM64** check for updates automatically. Open **Settings → Updates** to review the changes, download the package, then confirm installation. You can also disable automatic checks there. See [installation and recovery](client/README.md#updates-and-language).
- **Kindle Scribe** uses the [Mercury KPM repository](https://github.com/zentialEdwardSu/Mercury/releases/latest/download/manifest.v2.json). Follow the [Kindle instructions](kindle/README.md) to subscribe. Check manually from settings and confirm the Mercury update.

Each device follows its system language by default. Chinese locales select Simplified Chinese. Other locales select English. Choose **English**, **简体中文** or the system setting in the app. Diagnostic messages and release notes stay in English.

## Xiaomi Share on Windows

Enable **Settings → Xiaomi Share** to exchange files with HyperOS on the same IPv4 LAN. This optional Windows feature uses [mi-connect-lite](https://github.com/CakeAL/mi-connect-lite/tree/v0.3.1) in signed-out mode. The phone uses its system share sheet. Every incoming batch requires approval. See [setup and limitations](client/README.md#xiaomi-share-on-windows).

## Sharing between Windows and Android

Select a nearby device and invite it for a temporary session or use the persistent pairing flow below. Each batch in a temporary session requires a decision. Ending the session or losing the link removes the temporary authorization. A first encounter uses the device name for recognition without comparing a numeric code.

Choose files or folders, paste text, links or images for review, or share from Android. The task list shows aggregate progress by direction. Select a task to pause, resume or cancel it. Select completed batches independently in the gallery. Interrupted paired Wi-Fi Direct transfers can be retried manually for five minutes while both apps remain running.

## Your first transfer

Use [Mercury file protocol v3](protocol/README.md) on both devices. Update Windows, Android and Kindle together. The handshake rejects earlier versions.

1. Open Mercury on both devices and keep both apps visible for discovery. In **Devices**, select the other device and enter the six-digit code it displays.
2. Choose files, drag them into the Windows window or share them to Mercury from Android. Select the file count to review the queue. Removing an item leaves the original intact.
3. In **Transfer**, select the paired device. The recipient can accept or decline the entire batch. Mercury removes each item from the queue when the recipient confirms it was saved. If the connection drops, review the remaining items before retrying.

Mercury chooses a local connection automatically and asks before temporarily switching Wi-Fi networks. Automatic acceptance is off by default. You can enable it for individual paired devices. Permissions follow the authenticated identity even if you rename the device.

## Build from source

Install Python 3.11.4 or newer and Rust nightly, then follow the [client](client/README.md#build-from-source) or [Kindle](kindle/README.md#building-for-kindle) prerequisites. Run [build.py](build.py) from the repository root. Cargo resolves the pinned [peer-connection SDK](https://github.com/zentialEdwardSu/peer-connection/tree/fd8729d8508d47618451519f22c15317050199b7) used by CMake, Gradle and Zig.

```powershell
python build.py windows
python build.py android
python build.py android --arm64
python build.py kindle
```

These commands build **Mercury Dev** (`0.0.1-dev`), including optimized builds. You can install it alongside Mercury. It has its own settings, pairings and default inbox, and does not subscribe to production updates.

| Local target | Development package | Installed identity |
| --- | --- | --- |
| Windows | `Mercury-Dev-Windows-x64-0.0.1-dev.zip` | `Mercury-Dev.exe` and a Mercury Dev shortcut |
| Android | `Mercury-Dev-Android-{universal,arm64}-0.0.1-dev.apk` | `io.peerconnection.mercury.dev` |
| Kindle | `mercury-dev_0.0.1_kindlehf.kpkg` | `mercury-dev` with numeric KPM version `[0, 0, 1]` |

Use `python build.py --help` for the full list of targets. Add `--offline` once dependencies are cached.

### Build all three packages on Windows

Install both sets of prerequisites. Follow the [release guide](docs/release.md) to configure a permanent Android signing key and certificate fingerprint. The dry run only checks version edits.

```powershell
python build.py release 1.2.0 --dry-run
python build.py release 1.2.0
```

The script reads the Android SDK from `ANDROID_HOME` or `ANDROID_SDK_ROOT` and Zig from `ZIG` or `PATH`. You can also pass `--android-sdk` and `--zig`, or save machine-specific defaults in the ignored file `release.local.json` at the repository root.

```json
{
  "android_sdk": "C:/Android/Sdk",
  "zig": "C:/tools/zig/zig.exe"
}
```

After all builds pass, `dist/1.2.0/` contains the Windows x64 ZIP, signed Android ARM64 APK, Kindle HF KPM package, combined ZIP, KPM repository index and `SHA256SUMS.txt`. The local command verifies the executable version, APK version and signing certificate, and Kindle manifest. It leaves publication to the tag workflow.

GitHub Actions runs linters on branch pushes. A stable tag such as `v1.2.0` builds all three packages, generates English release notes with git-cliff and publishes a single verified GitHub Release. See [release setup and troubleshooting](docs/release.md).

By default the script restores source versions after building. Add `--keep-version` to retain the application manifest and lockfile updates on success. To repeat a build without replacing previous packages, pass a new directory such as `--out dist/1.2.0-rebuild`. Run `python -m unittest discover -s tests` to test the release workflow without building the apps.

## Contributing

Start with the [transfer core](core/README.md) for session handling or the [file protocol](protocol/README.md) for interoperability. The [Kindle exporter](kindle/export/README.md) handles notebook and annotation rendering. Run `cargo +nightly test --locked -p mercury-core` for core changes. For interface changes, run `npm ci` followed by `npm test` in `client` with Chrome installed.

## License & Attribution

Mercury is licensed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`). Third-party components retain their respective licenses.

The Rust implementation of the [Kindle export tool](kindle/export) references [kfxlib](https://github.com/Jenyk/scribe-local-export/tree/28bc8d6c47522738e776b62db9cc51e57355d9bc/kfxlib) from `Jenyk/scribe-local-export` for KDF/KFX format understanding and notebook rendering. The exporter runs without Python.
