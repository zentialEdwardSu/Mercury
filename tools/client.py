"""Tauri client builds and packaging."""
import ctypes
import os
import re
import shutil
import subprocess
import zipfile

from .common import CLIENT, TARGET, TAURI, app_config, run, sdk_root, tool


def npm(*args, env=None, offline=False):
    exe = tool("npm.cmd" if os.name == "nt" else "npm")
    suffix = ".cmd" if os.name == "nt" else ""
    if any(not (CLIENT / "node_modules/.bin" / (name + suffix)).is_file() for name in ("vite", "tauri")):
        run(exe, "ci", *(["--offline"] if offline else []), cwd=CLIENT, env=env)
    run(exe, "run", *args, cwd=CLIENT, env=env)


def check_exe(exe, version):
    api = ctypes.WinDLL("version")
    size = api.GetFileVersionInfoSizeW(str(exe), None)
    data = ctypes.create_string_buffer(size)
    info = ctypes.POINTER(ctypes.c_uint32)()
    length = ctypes.c_uint()
    if (not size or not api.GetFileVersionInfoW(str(exe), 0, size, data) or
            not api.VerQueryValueW(data, "\\", ctypes.byref(info), ctypes.byref(length))
            or length.value < 24 or info[0] != 0xFEEF04BD):
        raise ValueError(f"Cannot read version of {exe}")
    actual = f"{info[4] >> 16}.{info[4] & 65535}.{info[5] >> 16}"
    if actual != version:
        raise ValueError(f"Expected Mercury.exe {version}, found {actual}")


def windows(offline=False):
    if os.name != "nt":
        raise ValueError("The Windows target requires Visual Studio on Windows")
    version = app_config()["version"]
    sdk = sdk_root(TAURI / "Cargo.toml", "x86_64-pc-windows-msvc", offline)
    build = TARGET / "windows" / sdk.name
    stage = TARGET / f"Mercury-Windows-x64-{version}"
    run("cmake", "-S", CLIENT, "-B", build, "-A", "x64",
        f"-DPEER_SDK={sdk.as_posix()}", "-DBUILD_TESTING=ON")
    run("cmake", "--build", build, "--config", "Release", "--parallel")
    run("ctest", "--test-dir", build, "-C", "Release", "--output-on-failure")
    run("cmake", "--install", build, "--config", "Release", "--prefix", stage)
    npm("build", offline=offline)
    run("cargo", "+nightly", "build", "--locked", "--release", "--features",
        "custom-protocol", "--bin", "Mercury", *(["--offline"] if offline else []), cwd=TAURI)
    target = TAURI / os.getenv("CARGO_TARGET_DIR", "target")
    exe = target / "release/Mercury.exe"
    check_exe(exe, version)
    shutil.copyfile(exe, stage / "Mercury.exe")
    output = TARGET / f"{stage.name}.zip"
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED) as package:
        for name in ("Mercury.exe", "peer_connection_windows.dll", "vcruntime140.dll", "Install.ps1", "README.md"):
            package.write(stage / name, name)
    return output


def android(sdk, arm64=False, offline=False):
    gradle = TAURI / "gen/android/app"
    config = (gradle / "build.gradle.kts").read_text(encoding="utf-8")
    version = re.search(r'ndkVersion\s*=\s*"([\d.]+)"', config)
    if not version:
        raise ValueError("Missing Android ndkVersion in app/build.gradle.kts")
    ndk = sdk / "ndk" / version[1]
    if not ndk.is_dir():
        raise ValueError(f"Install the Android NDK at {ndk}")
    env = dict(os.environ, ANDROID_HOME=str(sdk), ANDROID_SDK_ROOT=str(sdk),
               ANDROID_NDK_HOME=str(ndk), NDK_HOME=str(ndk), RUSTUP_TOOLCHAIN="nightly",
               MERCURY_LOCAL_ARM64="1" if arm64 else "0",
               PATH=str(sdk / "platform-tools") + os.pathsep + os.environ["PATH"])
    if offline:
        env.update(CARGO_NET_OFFLINE="true", npm_config_offline="true", MERCURY_OFFLINE="1")

    # Share the Rust callback registry with Tauri. Only the JVM bindings come from the AAR.
    project = sdk_root(TAURI / "Cargo.toml", "aarch64-linux-android", offline) / "bindings/android"
    wrapper = project / ("gradlew.bat" if os.name == "nt" else "gradlew")
    run(wrapper, "--console", "plain", "-Ppeer.android.skipNative=true", "assembleRelease",
        *(["--offline"] if offline else []), cwd=project, env=env)
    aar = project / "build/outputs/aar/peer-android-release.aar"
    env["MERCURY_PEER_AAR"] = str(aar.resolve(strict=True))

    targets = ["--target", "aarch64", "--split-per-abi"] if arm64 else [
        "--debug", "--target", "aarch64", "--target", "x86_64"]
    npm("tauri", "--", "android", "build", *targets, "--apk", "--ci", env=env, offline=offline)
    name = "arm64/release/app-arm64-release.apk" if arm64 else "universal/debug/app-universal-debug.apk"
    return (gradle / "build/outputs/apk" / name).resolve(strict=True)
