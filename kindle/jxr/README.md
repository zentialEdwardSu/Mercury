# Mercury JPEG XR ARMv7 helper

`mercury-jxr` is the upstream Microsoft JPEG XR Porting Kit JxrDecApp, built from its maintained BSD-licensed fork. It is a standalone, statically linked little-endian ARMv7 hard-float ELF for the Kindle Scribe Cortex-A7. It has no runtime dependency on the Kindle's JPEG XR library.

## Source and fixed build inputs

- Source: https://github.com/mircomir/jxrlib/releases/tag/1.4.10
- Release: 1.4.10
- Commit: `7aba3a4137c432ab4329de16467f8f50143783ac`
- Archive: https://codeload.github.com/mircomir/jxrlib/tar.gz/7aba3a4137c432ab4329de16467f8f50143783ac
- Archive SHA-256: `7802444cf63baf451512f36dc8cf54c92602f31522d0dcbdbdf11b74d45e7922`
- Zig: 0.15.2, target `arm-linux.4.9-musleabihf`, CPU `cortex_a7`
- Executable size: 357,064 bytes
- Executable SHA-256: `a571cb00c665c7936ff1aac9fb57a6eade54146fb71b35ce2634f99e922cec13`

## Build on Windows

From PowerShell in this directory:

```powershell
.\build.ps1
```

Or supply the explicit Zig 0.15.2 executable:

```powershell
.\build.ps1 -Zig 'D:\KS_share\.local\cross\ziglang\zig.exe'
```

The script verifies the pinned archive, extracts a pristine copy, compiles the upstream C source list, verifies ARM32 hard-float and the absence of dynamic loader/program segments, then writes the decoder and all static-link license texts to this directory. The archive, source trees, and build caches stay in ignored .deps and .build subdirectories. A second independent extraction and build produced the identical executable SHA-256.

## Decode

```sh
chmod 755 mercury-jxr
./mercury-jxr -i input.jxr -o output.bmp -c 0
```

This selects the standard 24-bit BMP output. Use a disposable output path and inspect the decoder exit status before consuming the BMP.

## Verification

The final binary was inspected with GNU readelf and identified as ARM EABI5, v7, hard-float, VFP register ABI, with no dynamic section or program interpreter. QEMU 7.2.0 in cortex-a7 mode executed the ARM reference encoder on a generated 65×47 RGB image and the final ARM decoder on that JPEG XR file. The output was an uncompressed 24-bit BMP with an exact match for all 3,055 RGB pixels. No private Kindle document or image was used. The physical Kindle execution remains to be verified.

## License notices

Distribute `LICENSE.jxrlib`, `LICENSE.musl`, and `LICENSE.zig` together with the executable.
