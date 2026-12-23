# Mercury JPEG XR ARMv7 Helper (`mercury-jxr`)

`mercury-jxr` is a standalone, statically linked little-endian ARMv7 hard-float ELF build of `JxrDecApp` from the BSD-licensed `mircomir/jxrlib` fork of the Microsoft JPEG XR Porting Kit, targeting the Kindle Scribe Cortex-A7 with no runtime dependency on Kindle system libraries.

## Pinned Build Inputs

- **Upstream release:** [mircomir/jxrlib 1.4.10](https://github.com/mircomir/jxrlib/releases/tag/1.4.10)
- **Commit:** `7aba3a4137c432ab4329de16467f8f50143783ac`
- **Source archive:** `https://codeload.github.com/mircomir/jxrlib/tar.gz/7aba3a4137c432ab4329de16467f8f50143783ac`
- **Archive SHA-256:** `7802444cf63baf451512f36dc8cf54c92602f31522d0dcbdbdf11b74d45e7922`
- **Compiler:** Zig `0.15.2`, target `arm-linux.4.9-musleabihf`, CPU `cortex_a7`
- **Output binary size:** `357,064` bytes
- **Output binary SHA-256:** `a571cb00c665c7936ff1aac9fb57a6eade54146fb71b35ce2634f99e922cec13`

## Build on Windows

From PowerShell in `kindle/jxr/`:

```powershell
.\build.ps1
```

Or specify Zig `0.15.2` explicitly:

```powershell
.\build.ps1 -Zig 'path\to\zig.exe'
```

`build.ps1` downloads (if needed) and verifies the pinned tarball SHA-256, extracts a clean source tree, compiles the upstream C sources statically, checks the ELF32 header for little-endian ARM hard-float with no `PT_DYNAMIC` or `PT_INTERP` segments, and writes `mercury-jxr`, `LICENSE.jxrlib`, `LICENSE.musl`, and `LICENSE.zig` to `kindle/jxr/`. Caches and temporary trees remain under ignored `.deps/` and `.build/` directories.

## Usage

```sh
chmod 755 mercury-jxr
./mercury-jxr -i input.jxr -o output.bmp -c 0
```

`-c 0` selects standard uncompressed 24-bit BGR BMP output. Write to a disposable path and check the process exit status before reading the BMP.

## Third-Party License Notices

Distribute all three bundled license files alongside `mercury-jxr`:

- `LICENSE.jxrlib` — BSD 2-Clause License (`mircomir/jxrlib` / Microsoft Corp.)
- `LICENSE.musl` — MIT License and permissive subcomponent notices (musl libc)
- `LICENSE.zig` — MIT License (Zig contributors)
