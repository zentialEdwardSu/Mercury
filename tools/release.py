"""Build, sign and verify a coordinated Mercury release."""

import argparse
import base64
from contextlib import contextmanager
from dataclasses import dataclass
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

REPOSITORY = "zentialEdwardSu/Mercury"
PLATFORMS = ("windows", "android", "kindle")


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


@dataclass(frozen=True, repr=False)
class AndroidKey:
    keystore: bytes
    alias: str
    store_password: str
    key_password: str
    fingerprint: str

    @classmethod
    def take(cls):
        # Never pass signing credentials to npm, Gradle, Cargo or their subprocesses.
        def required(name):
            value = os.environ.pop("MERCURY_ANDROID_" + name, "")
            if not value:
                raise ValueError(f"Missing MERCURY_ANDROID_{name} (see docs/release.md)")
            return value

        fingerprint = required("CERT_SHA256").lower().replace(":", "")
        if not re.fullmatch("[0-9a-f]{64}", fingerprint):
            raise ValueError("Expected a SHA-256 fingerprint for the Android signing certificate")
        encoded = "".join(required("KEYSTORE_BASE64").split())
        if not encoded:
            raise ValueError("Empty MERCURY_ANDROID_KEYSTORE_BASE64")
        return cls(base64.b64decode(encoded, validate=True),
                   required("KEY_ALIAS"), required("STORE_PASSWORD"), required("KEY_PASSWORD"),
                   fingerprint)


def sign_apk(unsigned, apk, sdk, key):
    with tempfile.TemporaryDirectory() as temp:
        store = Path(temp) / "release.keystore"
        store.write_bytes(key.keystore)
        subprocess.run([
            "java", "-jar", client.android_tools(sdk) / "lib/apksigner.jar", "sign",
            "--ks", store, "--ks-key-alias", key.alias,
            "--ks-pass", "env:STORE_PASSWORD", "--key-pass", "env:KEY_PASSWORD",
            "--v4-signing-enabled", "false", "--out", apk, unsigned,
        ], check=True, env=dict(os.environ, STORE_PASSWORD=key.store_password, KEY_PASSWORD=key.key_password))


def check_apk(apk, sdk, version, fingerprint):
    info = client.check_apk_identity(apk, sdk, version=version, code=android_code(version), distribution=True)
    identifier = app_config()["identifier"]
    if "native-code: 'arm64-v8a'" not in info.splitlines() or "application-debuggable" in info:
        raise ValueError("Expected an optimized ARM64 APK")
    with zipfile.ZipFile(apk) as archive:
        library = archive.read("lib/arm64-v8a/libmercury_lib.so")
    prefix = "Java_" + identifier.replace(".", "_") + "_"
    for callback in ("DirectWatch_lost", "MainActivity_shareReady", "MainActivity_installerActive", "MercuryService_running",
                     "MercuryService_working", "MercuryPlugin_visibility"):
        if (prefix + callback).encode() + b"\0" not in library:
            raise ValueError(f"Missing Android JNI callback {prefix}{callback}")
    verify_signer(apk, client.android_tools(sdk) / "lib/apksigner.jar", fingerprint)


def verify_signer(apk, apksigner, fingerprint):
    output = subprocess.run(
        ["java", "-jar", apksigner, "verify", "--print-certs-pem", apk],
        check=True, stdout=subprocess.PIPE, encoding="utf-8",
    ).stdout
    if "CN=Android Debug" in output:
        raise ValueError("Cannot publish an APK signed with an Android debug key")
    # apksigner changes the human-readable signer labels between tool versions.
    # Pin the DER bytes of the single verified certificate instead.
    certificates = re.findall(r"^-----BEGIN CERTIFICATE-----\n(.*?)\n-----END CERTIFICATE-----$",
                              output, re.M | re.S)
    if len(certificates) != 1:
        raise ValueError(f"Expected one Android signing certificate, found {len(certificates)}")
    der = base64.b64decode("".join(certificates[0].split()), validate=True)
    if not der or hashlib.sha256(der).hexdigest() != fingerprint:
        raise ValueError("Android signing certificate does not match MERCURY_ANDROID_CERT_SHA256")


def check_kindle(package, version):
    with tarfile.open(package, "r:gz") as archive:
        member = archive.extractfile("manifest.json")
        if member is None:
            raise ValueError(f"Invalid manifest.json in {package}")
        with member:
            manifest = json.load(member)
    if (manifest["id"] != "mercury" or manifest["supported_platforms"] != ["kindlehf"] or
            manifest["version"] != list(map(int, version.split(".")))):
        raise ValueError(f"Expected Mercury {version} in {package}")
    return manifest


def sha256(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def kpm_index(package, version):
    manifest = check_kindle(package, version)
    entry = {field: manifest[field] for field in ("name", "author", "description")}
    artifact = {field: manifest[field] for field in ("version", "dependencies", "supported_platforms")}
    artifact.update(url=f"https://github.com/{REPOSITORY}/releases/download/v{version}/{package.name}",
                    sha256=sha256(package))
    entry["artifacts"] = [artifact]
    return {
        "manifest_version": 2, "id": "mercury", "name": "Mercury",
        "description": "Mercury releases for Kindle Scribe",
        "packages": {"mercury": entry},
    }


def write_checksums(stage):
    sums = stage / "SHA256SUMS.txt"
    with sums.open("w", encoding="ascii", newline="\n") as handle:
        for path in sorted(stage.iterdir()):
            if path != sums:
                handle.write(f"{sha256(path)}  {path.name}\n")


def bundle(stage, version):
    package = stage / f"mercury_{version}_kindlehf.kpkg"
    packages = (stage / f"Mercury-Windows-x64-{version}.zip",
                stage / f"Mercury-Android-arm64-{version}.apk", package)
    index = kpm_index(package, version)
    (stage / "manifest.v2.json").write_text(json.dumps(index, indent=2) + "\n", encoding="utf-8", newline="\n")
    combined = stage / f"Mercury-{version}-All.zip"
    with zipfile.ZipFile(combined, "w") as archive:
        for package in packages:
            archive.write(package, package.name)
    write_checksums(stage)


def prepare(stage, sdk, zig, offline, *, platforms=PLATFORMS):
    previous = os.environ.get("MERCURY_DISTRIBUTION")
    os.environ["MERCURY_DISTRIBUTION"] = "1"
    try:
        for platform in platforms:
            if platform == "windows":
                package = client.windows(offline=offline)
            elif platform == "android":
                package = client.android(sdk, arm64=True, offline=offline)
            elif platform == "kindle":
                package = kindle.build(zig, offline=offline)
            else:
                raise ValueError(f"Unknown release platform: {platform}")
            shutil.copyfile(package, stage / ("unsigned.apk" if platform == "android" else package.name))
    finally:
        if previous is None:
            os.environ.pop("MERCURY_DISTRIBUTION", None)
        else:
            os.environ["MERCURY_DISTRIBUTION"] = previous


def finish(stage, version, sdk, key):
    apk = stage / f"Mercury-Android-arm64-{version}.apk"
    unsigned = stage / "unsigned.apk"
    sign_apk(unsigned, apk, sdk, key)
    check_apk(apk, sdk, version, key.fingerprint)
    unsigned.unlink()
    bundle(stage, version)


def build(stage, version, sdk, zig, offline):
    key = AndroidKey.take()
    prepare(stage, sdk, zig, offline)
    finish(stage, version, sdk, key)


def release(args):
    version = args.version
    output = args.out.resolve() if args.out else ROOT / "dist" / version
    print(f"Mercury {version} | Windows x64, Android ARM64, Kindle HF -> {output}", flush=True)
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
