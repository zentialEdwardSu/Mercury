"""Tauri client builds and packaging."""
import ctypes
import os
import re
import shutil
import subprocess
import tempfile
import zipfile
from pathlib import Path

from .common import CLIENT, TARGET, TAURI, app_config, run, sdk_root, tool

AAPT2 = "aapt2.exe" if os.name == "nt" else "aapt2"
DEV_VERSION = "0.0.1-dev"


def npm(*args, env=None, offline=False):
    exe = tool("npm.cmd" if os.name == "nt" else "npm")
    suffix = ".cmd" if os.name == "nt" else ""
    if any(not (CLIENT / "node_modules/.bin" / (name + suffix)).is_file() for name in ("vite", "tauri")):
        run(exe, "ci", *(["--offline"] if offline else []), cwd=CLIENT, env=env)
    run(exe, "run", *args, cwd=CLIENT, env=env)


def check_exe(exe, version):
    api = ctypes.WinDLL("version")
    dword = ctypes.c_uint32
    pointer = ctypes.c_void_p
    api.GetFileVersionInfoSizeW.argtypes = [ctypes.c_wchar_p, ctypes.POINTER(dword)]
    api.GetFileVersionInfoSizeW.restype = dword
    api.GetFileVersionInfoW.argtypes = [ctypes.c_wchar_p, dword, dword, pointer]
    api.GetFileVersionInfoW.restype = ctypes.c_int
    api.VerQueryValueW.argtypes = [pointer, ctypes.c_wchar_p, ctypes.POINTER(pointer), ctypes.POINTER(ctypes.c_uint)]
    api.VerQueryValueW.restype = ctypes.c_int
    size = api.GetFileVersionInfoSizeW(str(exe), None)
    if not size:
        raise ValueError(f"Cannot read version of {exe}")
    data = ctypes.create_string_buffer(size)
    if not api.GetFileVersionInfoW(str(exe), 0, size, data):
        raise ValueError(f"Cannot read version of {exe}")

    def query(key, kind, minimum):
        value = pointer()
        length = ctypes.c_uint()
        if (not api.VerQueryValueW(data, key, ctypes.byref(value), ctypes.byref(length))
                or not value or length.value < minimum):
            raise ValueError(f"Cannot read {key} from {exe}")
        return ctypes.cast(value, kind)

    info = query("\\", ctypes.POINTER(dword), 24)
    if info[0] != 0xFEEF04BD:
        raise ValueError(f"Cannot read version of {exe}")
    actual = f"{info[4] >> 16}.{info[4] & 65535}.{info[5] >> 16}"
    if actual != version.split("-")[0]:
        raise ValueError(f"Expected Mercury.exe {version}, found {actual}")
    # The fixed numeric resource loses the Dev suffix. Verify the same name
    # and version Windows Explorer and the installer see, even at v0.0.1.
    translation = query(r"\VarFileInfo\Translation", ctypes.POINTER(ctypes.c_uint16), 4)
    root = fr"\StringFileInfo\{translation[0]:04x}{translation[1]:04x}"
    product = "Mercury Dev" if version == DEV_VERSION else "Mercury"
    for name, expected in (("ProductName", product), ("ProductVersion", version), ("FileVersion", version)):
        field = query(root + "\\" + name, ctypes.c_wchar_p, 1)
        if field.value != expected:
            raise ValueError(f"Expected {name} {expected} in {exe}, found {field.value}")


def windows(offline=False):
    if os.name != "nt":
        raise ValueError("The Windows target requires Visual Studio on Windows")
    distribution = os.getenv("MERCURY_DISTRIBUTION") == "1"
    version = app_config()["version"] if distribution else DEV_VERSION
    product = "Mercury" if distribution else "Mercury-Dev"
    sdk = sdk_root(TAURI / "Cargo.toml", "x86_64-pc-windows-msvc", offline)
    build = TARGET / "windows" / sdk.name
    stage = TARGET / f"{product}-Windows-x64-{version}"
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
    shutil.copyfile(exe, stage / f"{product}.exe")
    output = TARGET / f"{stage.name}.zip"
    with tempfile.TemporaryDirectory(dir=output.parent) as directory:
        temporary = Path(directory) / output.name
        with zipfile.ZipFile(temporary, "w", compression=zipfile.ZIP_DEFLATED) as package:
            for name in (f"{product}.exe", "peer_connection_windows.dll", "vcruntime140.dll", "Install.ps1", "README.md"):
                package.write(stage / name, name)
        temporary.replace(output)
    return output


def android_tools(sdk):
    tools = sorted((sdk / "build-tools").glob(f"*/{AAPT2}"),
                   key=lambda p: tuple(map(int, re.findall(r"\d+", p.parent.name))))
    if not tools:
        raise ValueError(f"Android SDK build-tools missing in {sdk}")
    return tools[-1].parent


def check_apk_identity(apk, sdk, *, version, code, distribution):
    info = subprocess.check_output([android_tools(sdk) / AAPT2, "dump", "badging", apk], encoding="utf-8")
    package = re.search(r"^package: (.*)$", info, re.M)
    namespace = app_config()["identifier"]
    app_id = namespace if distribution else namespace + ".dev"
    label = "Mercury" if distribution else "Mercury Dev"
    expected = (f"name='{app_id}'", f"versionName='{version}'", f"versionCode='{code}'")
    if (not package or not all(field in package[1] for field in expected)
            or f"application-label:'{label}'" not in info.splitlines()
            or f"launchable-activity: name='{namespace}.MainActivity'" not in info
            or ("name='android.permission.REQUEST_INSTALL_PACKAGES'" in info) != distribution):
        raise ValueError(f"Unexpected Android identity or update permission for {app_id} {version} in {apk}")
    return info


def android(sdk, arm64=False, offline=False):
    distribution = os.getenv("MERCURY_DISTRIBUTION") == "1"
    if distribution and not arm64:
        raise ValueError("Distribution builds require ARM64")
    gradle = TAURI / "gen/android/app"
    config = (gradle / "build.gradle.kts").read_text(encoding="utf-8")
    version = re.search(r'ndkVersion\s*=\s*"([\d.]+)"', config)
    if not version:
        raise ValueError("Missing Android ndkVersion in app/build.gradle.kts")
    ndk = sdk / "ndk" / version[1]
    if not ndk.is_dir():
        raise ValueError(f"Install the Android NDK at {ndk}")
    env = dict(os.environ, ANDROID_HOME=str(sdk), ANDROID_SDK_ROOT=str(sdk),
               ANDROID_NDK_HOME=str(ndk), ANDROID_NDK_ROOT=str(ndk), ANDROID_NDK=str(ndk),
               NDK_HOME=str(ndk), RUSTUP_TOOLCHAIN="nightly",
               PATH=str(sdk / "platform-tools") + os.pathsep + os.environ["PATH"])
    if offline:
        env.update(CARGO_NET_OFFLINE="true", npm_config_offline="true", MERCURY_OFFLINE="1")

    # Share the Rust callback registry with Tauri. Only the JVM bindings come from the AAR.
    project = sdk_root(TAURI / "Cargo.toml", "aarch64-linux-android", offline) / "bindings/android"
    # Cargo's SDK checkout stores gradlew as a regular, non-executable file.
    wrapper = [project / "gradlew.bat"] if os.name == "nt" else ["sh", project / "gradlew"]
    run(*wrapper, "--console", "plain", "-Ppeer.android.skipNative=true", "assembleRelease",
        *(["--offline"] if offline else []), cwd=project, env=env)
    aar = project / "build/outputs/aar/peer-android-release.aar"
    env["MERCURY_PEER_AAR"] = str(aar.resolve(strict=True))

    targets = ["--target", "aarch64", "--split-per-abi"] if arm64 else [
        "--debug", "--target", "aarch64", "--target", "x86_64"]
    npm("tauri", "--", "android", "build", *targets, "--apk", "--ci", env=env, offline=offline)
    apks = gradle / "build/outputs/apk"
    if distribution:
        return (apks / "arm64/release/app-arm64-release-unsigned.apk").resolve(strict=True)
    name = "arm64/release/app-arm64-release.apk" if arm64 else "universal/debug/app-universal-debug.apk"
    check_apk_identity(apks / name, sdk, version=DEV_VERSION, code=1, distribution=False)
    abi = "arm64" if arm64 else "universal"
    TARGET.mkdir(parents=True, exist_ok=True)
    output = TARGET / f"Mercury-Dev-Android-{abi}-{DEV_VERSION}.apk"
    shutil.copyfile(apks / name, output)
    return output
