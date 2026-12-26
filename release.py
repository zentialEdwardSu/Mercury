#!/usr/bin/env python3
"""Build a versioned Mercury Windows ZIP, local ARM64 APK and Kindle KPM package."""

import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parent
APK = "client/src-tauri/gen/android/app/build/outputs/apk/arm64/release/app-arm64-release.apk"


def version_arg(value):
    if not re.fullmatch(r"(?:0|[1-9][0-9]{0,3})(?:\.(?:0|[1-9][0-9]{0,2})){2}", value):
        raise argparse.ArgumentTypeError("use MAJOR.MINOR.PATCH with minor and patch below 1000")
    if android_code(value) > 2_100_000_000:
        raise argparse.ArgumentTypeError("version exceeds Android's versionCode limit")
    return value


def android_code(version):
    major, minor, patch = map(int, version.split("."))
    return max(4, major * 1_000_000 + minor * 1000 + patch)


def version_edits(root, version):
    """Prepare every edit before writing. Dependencies may share the old app version."""
    edits = {}
    for name in ("client/package.json", "client/package-lock.json",
                 "client/src-tauri/tauri.conf.json", "kindle/package/manifest.json"):
        path = root / name
        original = path.read_bytes()
        data = json.loads(original)
        data["version"] = list(map(int, version.split("."))) if name.startswith("kindle/") else version
        if name.endswith("package-lock.json"):
            data["packages"][""]["version"] = version
        newline = "\r\n" if b"\r\n" in original else "\n"
        updated = json.dumps(data, indent=2, ensure_ascii=False) + "\n"
        edits[path] = original, updated.replace("\n", newline).encode()

    for name, package in (("client/src-tauri/Cargo.toml", "mercury"),
                          ("client/src-tauri/Cargo.lock", "mercury"),
                          ("kindle/agent/Cargo.toml", "mercury-agent"),
                          ("Cargo.lock", "mercury-agent")):
        path = root / name
        original = path.read_bytes()
        pattern = rf'(?m)^(name = "{package}"\r?\nversion = ")[^"]+"'
        updated, count = re.subn(pattern, rf'\g<1>{version}"', original.decode())
        if count != 1:
            raise ValueError(f"{name}: expected exactly one version for {package}")
        edits[path] = original, updated.encode()
    return {p: pair for p, pair in edits.items() if pair[0] != pair[1]}


@contextmanager
def versioned_sources(edits, keep):
    applied = {}
    try:
        for path, (original, updated) in edits.items():
            if path.read_bytes() != original:
                raise ValueError(f"{path} changed before the build")
            path.write_bytes(updated)
            applied[path] = original, updated
        yield
        if keep:
            applied.clear()
    finally:
        for path, (original, updated) in applied.items():
            if path.read_bytes() == updated:
                path.write_bytes(original)
            else:
                print(f"Warning: preserving concurrent edits to {path}", file=sys.stderr)


def check_apk(apk, sdk, version):
    tools = sorted((sdk / "build-tools").glob("*/aapt2.exe"),
                   key=lambda p: tuple(map(int, re.findall(r"\d+", p.parent.name))))
    if not tools:
        raise ValueError(f"Android SDK build-tools missing in {sdk}")
    aapt = tools[-1]
    info = subprocess.check_output([aapt, "dump", "badging", apk], encoding="utf-8")
    package = re.search(r"^package: (.*)$", info, re.M)
    expected = ("name='io.peerconnection.transferdemo'", f"versionName='{version}'",
                f"versionCode='{android_code(version)}'")
    if not package or not all(field in package[1] for field in expected):
        raise ValueError(f"Expected Mercury {version} in {apk}")
    if "native-code: 'arm64-v8a'" not in info or "application-debuggable" in info:
        raise ValueError("Expected an optimized ARM64 APK")
    subprocess.run(["java", "-jar", aapt.parent / "lib/apksigner.jar", "verify", apk], check=True)


def check_kindle(package, version):
    with tarfile.open(package, "r:gz") as archive:
        manifest = json.load(archive.extractfile("manifest.json"))
    if manifest["id"] != "mercury" or manifest["version"] != list(map(int, version.split("."))):
        raise ValueError(f"Expected Mercury {version} in {package}")


def bundle(stage, version):
    packages = sorted(stage.iterdir())
    combined = stage / f"Mercury-{version}-All.zip"
    with zipfile.ZipFile(combined, "w") as archive:
        for package in packages:
            archive.write(package, package.name)
    with (stage / "SHA256SUMS.txt").open("w", encoding="ascii", newline="\n") as sums:
        for path in [*packages, combined]:
            with path.open("rb") as handle:
                digest = hashlib.file_digest(handle, "sha256").hexdigest()
            sums.write(f"{digest}  {path.name}\n")


def build(stage, version, sdk, zig):
    def run(*cmd):
        print("+", subprocess.list2cmdline(cmd), flush=True)
        subprocess.run(cmd, cwd=ROOT, check=True)

    ps = [shutil.which("pwsh") or "powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]
    run(*ps, "client/Build-Windows.ps1")
    windows = f"Mercury-Windows-x64-{version}.zip"
    shutil.copyfile(ROOT / "target" / windows, stage / windows)

    run(*ps, "client/Build-Android.ps1", "-LocalArm64", "-AndroidSdk", sdk)
    apk = stage / f"Mercury-Android-arm64-{version}-local.apk"
    shutil.copyfile(ROOT / APK, apk)
    check_apk(apk, sdk, version)

    run(sys.executable, "kindle/build-windows.py", "--zig", zig)
    kindle = f"mercury_{version}_kindlehf.kpkg"
    shutil.copyfile(ROOT / "target/mercury" / kindle, stage / kindle)
    check_kindle(stage / kindle, version)
    bundle(stage, version)


def release(args):
    version = args.version
    output = args.out.resolve() if args.out else ROOT / "dist" / version
    local = ROOT / "release.local.json"
    config = json.loads(local.read_bytes()) if local.is_file() else {}
    sdk = (args.android_sdk or os.getenv("ANDROID_HOME") or os.getenv("ANDROID_SDK_ROOT")
           or config.get("android_sdk"))
    zig = args.zig or os.getenv("ZIG") or config.get("zig", "zig")
    print(f"Mercury {version} | Windows x64, Android ARM64 (local key), Kindle HF -> {output}", flush=True)
    if args.dry_run:
        for path in version_edits(ROOT, version):
            print(f"  update {path.relative_to(ROOT)}")
        print(f"Android SDK: {sdk or 'missing'}\nZig: {zig}\nAndroid versionCode: {android_code(version)}")
        return
    if os.name != "nt":
        raise ValueError("run the three-platform build on Windows")
    if output.exists():
        raise ValueError(f"{output} already exists. Specify a new directory with --out")
    if not sdk or not Path(sdk).is_dir():
        raise ValueError("set ANDROID_HOME or pass --android-sdk")
    if not shutil.which(zig):
        raise ValueError("set ZIG or pass --zig pointing to Zig 0.15.2")

    # Serialize builds sharing Tauri, Gradle and Cargo outputs. Windows removes the lock on close.
    (ROOT / "target").mkdir(exist_ok=True)
    try:
        lock = os.open(ROOT / "target/release.lock", os.O_CREAT | os.O_EXCL | os.O_RDWR | os.O_TEMPORARY)
    except FileExistsError:
        raise ValueError("another Mercury release build is running") from None
    with os.fdopen(lock, "w"):
        output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=output.parent, prefix=".mercury-") as temp:
            stage = Path(temp) / "packages"
            stage.mkdir()
            with versioned_sources(version_edits(ROOT, version), args.keep_version):
                build(stage, version, Path(sdk).resolve(), Path(shutil.which(zig)).resolve())
                stage.rename(output)
    print(f"Release ready: {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", type=version_arg, help="MAJOR.MINOR.PATCH, e.g. 1.1.12")
    parser.add_argument("--out", type=Path, help="new output directory (default: dist/<version>)")
    parser.add_argument("--keep-version", action="store_true", help="keep source version edits after success")
    parser.add_argument("--android-sdk", help="Android SDK directory (default: ANDROID_HOME or ANDROID_SDK_ROOT)")
    parser.add_argument("--zig", help="Zig executable (default: ZIG or zig on PATH)")
    parser.add_argument("--dry-run", action="store_true", help="show planned changes without writing or building")
    args = parser.parse_args()
    try:
        release(args)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError, tarfile.TarError) as exc:
        parser.exit(1, f"Release failed: {exc}\n")


if __name__ == "__main__":
    main()
