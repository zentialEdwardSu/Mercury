"""Build the Kindle package from Windows. Requires LLVM, Zig 0.15.2 and GNU readelf."""
from pathlib import Path
import argparse
import os
import shutil
import subprocess
import sys

from peer_sdk import sdk_root


def main():
    project = Path(__file__).resolve().parents[1]
    kindle = project / "kindle"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kfx", type=Path, default=kindle / "export")
    parser.add_argument("--share", type=Path, help="directory containing floating.c and build.py")
    parser.add_argument("--jxr", type=Path, help="directory containing mercury-jxr and licenses")
    parser.add_argument("--zig", default=os.environ.get("ZIG", "zig"))
    parser.add_argument("--out", type=Path, default=project / "target" / "mercury")
    parser.add_argument("--offline", action="store_true")
    args = parser.parse_args()
    target = "armv7-unknown-linux-musleabihf"
    stage = args.out.resolve()
    stage.mkdir(parents=True, exist_ok=True)
    zig = shutil.which(args.zig) or str(Path(args.zig).resolve())
    env = dict(os.environ, CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER="rust-lld",
               CC_armv7_unknown_linux_musleabihf="clang", AR_armv7_unknown_linux_musleabihf="llvm-ar",
               ZIG_GLOBAL_CACHE_DIR=str(stage / "zig-global"), ZIG_LOCAL_CACHE_DIR=str(stage / "zig-local"))
    env["CARGO_TARGET_DIR"] = str(project / "target")
    # Clang targets musl for bundled SQLite. Use the matching headers from Zig.
    include = Path(zig).parent / "lib" / "libc" / "include"
    headers = ("arm-linux-musl", "generic-musl", "arm-linux-any", "any-linux-any")
    if (include / "generic-musl").is_dir():
        flags = " ".join(f'-isystem "{(include / name).as_posix()}"' for name in headers)
        env["CFLAGS_armv7_unknown_linux_musleabihf"] = flags
        env["CC_SHELL_ESCAPED_FLAGS"] = "1"

    def run(*cmd):
        subprocess.run(cmd, cwd=project, env=env, check=True)

    cargo = ["cargo", "+nightly", "build", "--release", "--locked", "--target", target]
    if args.offline:
        cargo.append("--offline")
    run(*cargo, "-p", "mercury-agent")
    run(*cargo, "--manifest-path", args.kfx.resolve() / "Cargo.toml")
    for binary in ("mercury-agent", "mercury-kfx"):
        shutil.copyfile(project / "target" / target / "release" / binary, stage / binary)
    jxr = args.jxr or args.kfx.resolve().parent / "jxr"
    for name in ("mercury-jxr", "LICENSE.jxrlib", "LICENSE.musl", "LICENSE.zig"):
        shutil.copyfile(jxr / name, stage / name)
    native = sdk_root(args.offline) / "native" / "kindle"
    obj = stage / "library_hash.o"
    run(zig, "build-obj", native / "library_hash.zig", "-target", "thumb-linux-gnueabihf.2.35",
        "-mcpu", "cortex_a7", "-lc", "-O", "ReleaseSmall", "-fPIC", f"-femit-bin={obj}")
    cc = [zig, "cc", "-target", "arm-linux-gnueabihf.2.35", "-mcpu=cortex_a7",
          "-std=c11", "-Wall", "-Wextra", "-Werror", "-O2", "-g0",
          "-Wl,--strip-debug,-z,relro,-z,now"]
    run(*cc, *(native / name for name in ("helper.c", "beacon.c", "ace_runtime.c", "gatt.c", "ipc.c")),
        obj, "-ldl", "-o", stage / "mercury-ble")
    run(*cc, kindle / "ui-gtk" / "main.c", "-ldl", "-o", stage / "mercury-ui")
    share = args.share.resolve() if args.share else kindle / "share"
    run(sys.executable, share / "build.py", "floating", "--output", stage / "mercury-share")
    run(sys.executable, kindle / "package" / "build-package.py", "--bin-dir", stage, "--output-dir", stage)


if __name__ == "__main__":
    main()
