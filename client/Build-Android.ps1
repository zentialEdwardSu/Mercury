param(
    [string]$AndroidSdk = $env:ANDROID_HOME,
    [switch]$RefreshPeerSdk,
    [switch]$LocalArm64
)

$ErrorActionPreference = 'Stop'
$clientRoot = $PSScriptRoot
$sdkAar = Join-Path $clientRoot 'android-support/libs/peer-android-release.aar'
$ndkVersion = '30.0.16248370'

if (-not $AndroidSdk) { $AndroidSdk = $env:ANDROID_SDK_ROOT }
if (-not $AndroidSdk -or -not (Test-Path -LiteralPath $AndroidSdk -PathType Container)) {
    throw 'Android SDK not found. Set ANDROID_HOME or pass -AndroidSdk.'
}
$AndroidSdk = (Resolve-Path -LiteralPath $AndroidSdk).Path
$ndk = Join-Path $AndroidSdk "ndk/$ndkVersion"
if (-not (Test-Path -LiteralPath $ndk -PathType Container)) {
    throw "Install Android NDK $ndkVersion in $AndroidSdk."
}
if (-not (Test-Path -LiteralPath (Join-Path $AndroidSdk 'platforms/android-37.0/android.jar'))) {
    throw "Install Android SDK Platform 37 in $AndroidSdk."
}

$env:ANDROID_HOME = $AndroidSdk
$env:ANDROID_SDK_ROOT = $AndroidSdk
$env:ANDROID_NDK_HOME = $ndk
$env:NDK_HOME = $ndk
$env:RUSTUP_TOOLCHAIN = 'nightly'
$env:PATH = "$(Join-Path $AndroidSdk 'platform-tools');$env:PATH"

$androidTargets = @(rustup target list --installed --toolchain nightly)
if ($LASTEXITCODE -ne 0 -or $androidTargets -notcontains 'aarch64-linux-android' -or (!$LocalArm64 -and $androidTargets -notcontains 'x86_64-linux-android')) {
    throw 'Install the nightly Rust toolchain and both targets: rustup target add --toolchain nightly aarch64-linux-android x86_64-linux-android'
}

$PeerSdkRoot = & (Join-Path $PSScriptRoot 'Resolve-PeerSdk.ps1')
$sdkVersion = $PeerSdkRoot + $(if ($LocalArm64) { ":arm64" } else { ":dual" })
$stamp = "$sdkAar.sdk-version"
if ($RefreshPeerSdk -or -not (Test-Path -LiteralPath $sdkAar -PathType Leaf) -or
    (Get-Content -LiteralPath $stamp -ErrorAction SilentlyContinue) -ne $sdkVersion) {
    if (-not (Get-Command cargo-ndk -ErrorAction SilentlyContinue)) { throw "Install cargo-ndk with cargo install cargo-ndk." }
    cargo +nightly fetch --locked --manifest-path (Join-Path $PeerSdkRoot 'Cargo.toml') --target aarch64-linux-android --target x86_64-linux-android
    if ($LASTEXITCODE) { throw 'Failed to fetch Android SDK dependencies.' }
    $sdkProject = Join-Path $PeerSdkRoot 'bindings/android'
    $previousTarget = $env:CARGO_TARGET_DIR
    $env:CARGO_TARGET_DIR = Join-Path $clientRoot '../target/android-native-mercury'
    Push-Location -LiteralPath $sdkProject
    try {
        $gradleArgs = @("assembleRelease", "--console", "plain")
        if ($LocalArm64) { $gradleArgs += "-Ppeer.android.abis=arm64-v8a" }
        & .\gradlew.bat @gradleArgs
        if ($LASTEXITCODE -ne 0) { throw 'Peer SDK AAR build failed.' }
        $aarDir = Split-Path -Parent $sdkAar
        New-Item -ItemType Directory -Force -Path $aarDir | Out-Null
        Copy-Item -LiteralPath (Join-Path $sdkProject 'build/outputs/aar/peer-android-release.aar') -Destination $sdkAar -Force
    } finally {
        Pop-Location
        $env:CARGO_TARGET_DIR = $previousTarget
    }
    Set-Content -LiteralPath $stamp -Value $sdkVersion -Encoding UTF8
}

if (-not (Test-Path -LiteralPath $sdkAar -PathType Leaf)) {
    throw 'The peer SDK AAR is missing. Run with -RefreshPeerSdk to rebuild it.'
}

$oldMode = $env:MERCURY_LOCAL_ARM64
Push-Location -LiteralPath $clientRoot
try {
    if ($LocalArm64) { $env:MERCURY_LOCAL_ARM64 = '1' } else { $env:MERCURY_LOCAL_ARM64 = $null }
    if (-not (Test-Path -LiteralPath 'node_modules/.bin/tauri.cmd')) {
        npm ci
        if ($LASTEXITCODE -ne 0) { throw 'npm dependency installation failed.' }
    }
    $apks = Join-Path $clientRoot 'src-tauri/gen/android/app/build/outputs/apk'
    if ($LocalArm64) {
        $apk = Join-Path $apks 'arm64/release/app-arm64-release.apk'
        npm run tauri -- android build --target aarch64 --split-per-abi --apk --ci
    } else {
        $apk = Join-Path $apks 'universal/debug/app-universal-debug.apk'
        npm run tauri -- android build --debug --target aarch64 --target x86_64 --apk --ci
    }
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $apk -PathType Leaf)) {
        throw 'Mercury APK build failed.'
    }
    $result = Get-Item -LiteralPath $apk
    Write-Host "APK: $($result.FullName) ($($result.Length) bytes)"
    Write-Host "SHA256: $((Get-FileHash -Algorithm SHA256 -LiteralPath $apk).Hash)"
} finally {
    $env:MERCURY_LOCAL_ARM64 = $oldMode
    Pop-Location
}
