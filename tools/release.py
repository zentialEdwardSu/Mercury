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

from . import client, kindle
from .common import ROOT, android_sdk, app_config, zig_tool


def version_arg(value):
    if not re.fullmatch(r"(?:0|[1-9][0-9]{0,3})(?:\.(?:0|[1-9][0-9]{0,2})){2}", value):
        raise argparse.ArgumentTypeError("use MAJOR.MINOR.PATCH with minor and patch below 1000")
    if not 1 <= android_code(value) <= 2_100_000_000:
        raise argparse.ArgumentTypeError("version is outside Android's versionCode range")
    return value


def android_code(version):
    major, minor, patch = map(int, version.split("."))
    return major * 1_000_000 + minor * 1000 + patch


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
    identifier = app_config()["identifier"]
    expected = (f"name='{identifier}'", f"versionName='{version}'",
                f"versionCode='{android_code(version)}'")
    if not package or not all(field in package[1] for field in expected):
        raise ValueError(f"Expected Mercury {version} in {apk}")
    if "native-code: 'arm64-v8a'" not in info.splitlines() or "application-debuggable" in info:
        raise ValueError("Expected an optimized ARM64 APK")
    with zipfile.ZipFile(apk) as archive:
        library = archive.read("lib/arm64-v8a/libmercury_lib.so")
    prefix = "Java_" + identifier.replace(".", "_") + "_"
    for callback in ("DirectWatch_lost", "MainActivity_shareReady", "MercuryService_running",
                     "MercuryService_working", "MercuryPlugin_visibility"):
        if (prefix + callback).encode() + b"\0" not in library:
            raise ValueError(f"Missing Android JNI callback {prefix}{callback}")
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


def build(stage, version, sdk, zig, offline):
    windows = client.windows(offline=offline)
    shutil.copyfile(windows, stage / windows.name)
    apk = stage / f"Mercury-Android-arm64-{version}-local.apk"
    shutil.copyfile(client.android(sdk, arm64=True, offline=offline), apk)
    check_apk(apk, sdk, version)
    package = kindle.build(zig, offline=offline)
    shutil.copyfile(package, stage / package.name)
    check_kindle(stage / package.name, version)
    bundle(stage, version)


def release(args):
    version = args.version
    output = args.out.resolve() if args.out else ROOT / "dist" / version
    print(f"Mercury {version} | Windows x64, Android ARM64 (local key), Kindle HF -> {output}", flush=True)
    if args.dry_run:
        for path in version_edits(ROOT, version):
            print(f"  update {path.relative_to(ROOT)}")
        print(f"Android versionCode: {android_code(version)}")
        return
    if os.name != "nt":
        raise ValueError("run the three-platform build on Windows")
    if output.exists():
        raise ValueError(f"{output} already exists. Specify a new directory with --out")
    sdk = android_sdk(args)
    zig = zig_tool(args)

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
                build(stage, version, sdk, zig, args.offline)
                stage.rename(output)
    print(f"Release ready: {output}")
