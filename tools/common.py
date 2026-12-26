"""Shared paths, Cargo dependency resolution and build commands."""
import json
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
CLIENT = ROOT / "client"
TAURI = CLIENT / "src-tauri"
KINDLE = ROOT / "kindle"
TARGET = ROOT / "target"
ARM = "armv7-unknown-linux-musleabihf"


def run(*args, cwd=ROOT, env=None):
    print("+", subprocess.list2cmdline(args), flush=True)
    subprocess.run(args, cwd=cwd, env=env, check=True)


def tool(name):
    found = shutil.which(name)
    if not found:
        raise ValueError(f"Required tool not found: {name}")
    return Path(found).resolve()


def settings():
    local = ROOT / "release.local.json"
    return json.loads(local.read_bytes()) if local.is_file() else {}


def android_sdk(args):
    value = (args.android_sdk or os.getenv("ANDROID_HOME") or os.getenv("ANDROID_SDK_ROOT")
             or settings().get("android_sdk"))
    if not value or not Path(value).is_dir():
        raise ValueError("Set ANDROID_HOME or pass --android-sdk")
    return Path(value).resolve()


def zig_tool(args):
    return tool(args.zig or os.getenv("ZIG") or settings().get("zig", "zig"))


def sdk_root(manifest, target, offline):
    """Use the checkout Cargo resolved for this target, including its locked revision."""
    cmd = ["cargo", "+nightly", "metadata", "--locked", "--format-version", "1",
           "--manifest-path", manifest, "--filter-platform", target]
    if offline:
        cmd.append("--offline")
    data = json.loads(subprocess.check_output(cmd, cwd=ROOT))
    runtime, = (p for p in data["packages"] if p["name"] == "peer-runtime")
    return Path(runtime["manifest_path"]).parents[2]


def app_config():
    return json.loads((TAURI / "tauri.conf.json").read_bytes())
