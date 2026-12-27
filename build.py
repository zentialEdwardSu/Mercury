#!/usr/bin/env python3
"""Build Mercury from the repository root."""
import argparse
import os
from pathlib import Path
import subprocess
import tarfile

from tools import client, kindle, release
from tools.common import android_sdk, zig_tool


def main():
    # Only release.prepare may opt the three compilers into the shipping identity.
    os.environ.pop("MERCURY_DISTRIBUTION", None)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="target", required=True)
    windows = commands.add_parser("windows", help="Mercury Dev Windows x64 application and ZIP")
    android = commands.add_parser("android", help="Mercury Dev ARM64 and x86_64 debug APK")
    android.add_argument("--arm64", action="store_true", help="optimized Mercury Dev ARM64 APK signed with the local key")
    reader = commands.add_parser("kindle", help="Mercury Dev ARMv7 HF application and KPM package")
    decoder = commands.add_parser("jxr", help="rebuild the pinned JPEG XR decoder under target/jxr")
    bundle = commands.add_parser("release", help="build three packages with an Android release key (docs/release.md)")
    bundle.add_argument("version", type=release.version_arg, help="MAJOR.MINOR.PATCH")
    bundle.add_argument("--out", type=Path, help="new output directory (default: dist/<version>)")
    bundle.add_argument("--keep-version", action="store_true", help="keep version edits after success")
    bundle.add_argument("--dry-run", action="store_true", help="show planned edits without building")
    for cmd in (android, bundle):
        cmd.add_argument("--android-sdk", help="Android SDK directory")
    for cmd in (reader, decoder, bundle):
        cmd.add_argument("--zig", help="path to Zig 0.15.2")
    for cmd in (windows, android, reader, decoder, bundle):
        cmd.add_argument("--offline", action="store_true", help="use cached dependencies")
    args = parser.parse_args()
    try:
        if args.target == "release":
            return release.release(args)
        if args.target == "windows":
            output = client.windows(args.offline)
        elif args.target == "android":
            output = client.android(android_sdk(args), args.arm64, args.offline)
        elif args.target == "kindle":
            output = kindle.build(zig_tool(args), args.offline)
        elif args.target == "jxr":
            output = kindle.jxr(zig_tool(args), args.offline)
        print(output)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError, tarfile.TarError) as exc:
        parser.exit(1, f"Build failed: {exc}\n")


if __name__ == "__main__":
    main()
