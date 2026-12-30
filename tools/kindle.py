"""Build Rust tools and the native Zig targets for Kindle HF."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

from . import kpm
from .common import ARM, KINDLE, ROOT, TARGET, run, sdk_root

JXR_REV = "7aba3a4137c432ab4329de16467f8f50143783ac"
JXR_SHA256 = "7802444cf63baf451512f36dc8cf54c92602f31522d0dcbdbdf11b74d45e7922"


def zig_env(zig):
    if subprocess.check_output([zig, "version"], text=True).strip() != "0.15.2":
        raise ValueError("Kindle requires Zig 0.15.2")
    return dict(os.environ, ZIG_GLOBAL_CACHE_DIR=str(TARGET / "zig-global"),
                ZIG_LOCAL_CACHE_DIR=str(TARGET / "zig-local"))


def build(zig, offline=False):
    env = zig_env(zig)
    stage = TARGET / kpm.package_config()["id"]
    stage.mkdir(parents=True, exist_ok=True)
    sdk = sdk_root(ROOT / "Cargo.toml", ARM, offline)
    if sys.platform.startswith("linux"):
        run(zig, "build", "test", cwd=KINDLE, env=env)
    official = str(kpm.distribution()).lower()
    run(zig, "build", "--prefix", stage, f"-Dpeer-sdk={sdk}", f"-Ddistribution={official}", cwd=KINDLE, env=env)

    # Rust links its own musl runtime. Compile bundled SQLite against matching headers.
    include = zig.parent / "lib/libc/include"
    if not (include / "generic-musl").is_dir():
        raise ValueError(f"Missing Zig libc headers under {include}")
    headers = ("arm-linux-musl", "generic-musl", "arm-linux-any", "any-linux-any")
    flags = " ".join(f'-isystem "{(include / name).as_posix()}"' for name in headers)
    env.update(CARGO_TARGET_DIR=str(TARGET), CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER="rust-lld",
               CC_armv7_unknown_linux_musleabihf="clang", AR_armv7_unknown_linux_musleabihf="llvm-ar",
               CFLAGS_armv7_unknown_linux_musleabihf=flags, CC_SHELL_ESCAPED_FLAGS="1")
    cargo = ["cargo", "+nightly", "build", "--release", "--locked", "--target", ARM]
    if offline:
        cargo.append("--offline")
    # Cargo's final binary path is shared between invocations, even when a
    # compile-time env value differs. Keep parallel Dev and release agents apart.
    agent_target = stage / "cargo"
    agent_env = dict(env, CARGO_TARGET_DIR=str(agent_target),
                     MERCURY_DISTRIBUTION="1" if kpm.distribution() else "0")
    run(*cargo, "-p", "mercury-agent", env=agent_env)
    shutil.copy(agent_target / ARM / "release/mercury-agent", stage / "mercury-agent")
    run(*cargo, "--manifest-path", KINDLE / "export/Cargo.toml", env=env)
    shutil.copy(TARGET / ARM / "release/mercury-kfx", stage / "mercury-kfx")
    for name in ("mercury-jxr", *kpm.LICENSES):
        shutil.copy(KINDLE / "jxr" / name, stage / name)
    return kpm.build(stage, stage)


def jxr(zig, offline=False):
    """Only the explicit jxr target fetches sources. Ordinary packages use the checked-in decoder."""
    env = zig_env(zig)
    stage = TARGET / "jxr"
    stage.mkdir(parents=True, exist_ok=True)
    archive = stage / f"jxrlib-{JXR_REV}.tar.gz"
    if not archive.is_file():
        if offline:
            raise ValueError(f"Missing offline source archive {archive}")
        url = f"https://codeload.github.com/mircomir/jxrlib/tar.gz/{JXR_REV}"
        with tempfile.TemporaryDirectory(dir=stage) as directory:
            temporary = Path(directory) / archive.name
            digest = hashlib.sha256()
            size = 0
            with urllib.request.urlopen(url, timeout=60) as response, temporary.open("xb") as output:
                while chunk := response.read(64 * 1024):
                    size += len(chunk)
                    if size > 32 * 1024 * 1024:
                        raise ValueError("jxrlib download too large")
                    digest.update(chunk)
                    output.write(chunk)
            if digest.hexdigest() != JXR_SHA256:
                raise ValueError("jxrlib download hash mismatch")
            temporary.replace(archive)
    with archive.open("rb") as handle, tempfile.TemporaryDirectory(dir=stage) as tmp:
        if hashlib.file_digest(handle, "sha256").hexdigest() != JXR_SHA256:
            raise ValueError("jxrlib archive hash mismatch")
        handle.seek(0)
        with tarfile.open(fileobj=handle, mode="r:gz") as package:
            package.extractall(tmp, filter="data")
        source = Path(tmp) / f"jxrlib-{JXR_REV}"
        run(zig, "build", "jxr", "--prefix", stage, f"-Djxr-source={source}", cwd=KINDLE, env=env)
        binary = stage / "mercury-jxr"
        data = kpm.verify_elf(binary, True)
        shutil.copyfile(source / "LICENSE", stage / "LICENSE.jxrlib")
        shutil.copyfile(zig.parent / "LICENSE", stage / "LICENSE.zig")
        shutil.copyfile(zig.parent / "lib/libc/musl/COPYRIGHT", stage / "LICENSE.musl")
    print(f"{hashlib.sha256(data).hexdigest()}  {binary}")
    return binary
