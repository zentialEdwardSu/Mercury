param(
    [switch]$RefreshPeerSdk
)
$ErrorActionPreference = 'Stop'
$target = Join-Path $PSScriptRoot '../target'
$config = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'src-tauri/tauri.conf.json') -Raw | ConvertFrom-Json
$version = $config.version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid Mercury version in tauri.conf.json' }
$folder = Join-Path $target "Mercury-Windows-x64-$version"
$native = Join-Path $target 'mercury-native'
$dll = Join-Path $native 'win32-x86-64/peer_connection_windows.dll'
$PeerSdkRoot = & (Join-Path $PSScriptRoot 'Resolve-PeerSdk.ps1')
$sdkVersion = $PeerSdkRoot
$stamp = "$dll.sdk-version"
if ($RefreshPeerSdk -or -not (Test-Path -LiteralPath $dll -PathType Leaf) -or
    (Get-Content -LiteralPath $stamp -ErrorAction SilentlyContinue) -ne $sdkVersion) {
    & (Join-Path $PeerSdkRoot 'native/windows/build-native.ps1') -OutputDirectory $native -BuildDirectory (Join-Path $target "mercury-native-build/$(Split-Path -Leaf $PeerSdkRoot)") -RunTests
    Set-Content -LiteralPath $stamp -Value $sdkVersion -Encoding UTF8
}
Push-Location -LiteralPath $PSScriptRoot
try {
    if (-not (Test-Path -LiteralPath 'node_modules/.bin/vite.cmd')) {
        npm ci
        if ($LASTEXITCODE -ne 0) { throw 'npm ci failed' }
    }
    npm run build
    if ($LASTEXITCODE -ne 0) { throw 'UI build failed' }
    cargo +nightly build --locked --manifest-path src-tauri/Cargo.toml --release --features custom-protocol --bin Mercury
    if ($LASTEXITCODE -ne 0) { throw 'Cargo build failed' }
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    $cargoOut = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'src-tauri/target' }
    $exe = Get-Item -LiteralPath (Join-Path $cargoOut 'release/Mercury.exe')
    if ($exe.VersionInfo.ProductVersion -ne $version) {
        throw "Expected Mercury.exe $version, got $($exe.VersionInfo.ProductVersion)"
    }
    Copy-Item -LiteralPath $exe.FullName -Destination $folder -Force
    Copy-Item -LiteralPath $dll -Destination $folder -Force
    $locator = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'Microsoft Visual Studio/Installer/vswhere.exe'
    $vs = & $locator -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    $runtime = Get-ChildItem -LiteralPath (Join-Path $vs 'VC/Redist/MSVC') -Filter vcruntime140.dll -File -Recurse |
        Where-Object { $_.FullName -match '\\x64\\Microsoft\.VC\d+\.CRT\\vcruntime140.dll$' -and $_.FullName -notmatch '\\onecore\\' } |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $runtime) { throw 'Visual C++ x64 runtime not found' }
    Copy-Item -LiteralPath $runtime.FullName -Destination $folder -Force
    Copy-Item -LiteralPath 'Install.ps1','README.md' -Destination $folder -Force
    $items = 'Mercury.exe','peer_connection_windows.dll','vcruntime140.dll','Install.ps1','README.md' |
        ForEach-Object { Join-Path $folder $_ }
    Compress-Archive -LiteralPath $items -DestinationPath "$folder.zip" -Force
    Get-FileHash -LiteralPath "$folder.zip" -Algorithm SHA256
} finally { Pop-Location }
