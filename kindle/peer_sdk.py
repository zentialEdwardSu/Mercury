"""Locate native Kindle sources in Cargo's locked peer-connection checkout."""
import json
from pathlib import Path
import subprocess


def sdk_root(offline=False):
    cmd = ["cargo", "+nightly", "metadata", "--locked", "--format-version", "1",
           "--filter-platform", "armv7-unknown-linux-musleabihf"]
    if offline:
        cmd.append("--offline")
    data = json.loads(subprocess.check_output(cmd, cwd=Path(__file__).resolve().parents[1]))
    runtime = next(pkg for pkg in data["packages"] if pkg["name"] == "peer-runtime")
    return Path(runtime["manifest_path"]).parents[2]


if __name__ == "__main__":
    print(sdk_root())
