param([switch]$Rollback)
$ErrorActionPreference = 'Stop'
function Assert-MercuryPath([string]$Path, [switch]$Directory, [switch]$Optional) {
    try {
        $entry = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    } catch [System.Management.Automation.ItemNotFoundException] {
        if ($Optional) { return }
        throw
    }
    if (($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        ($entry.PSIsContainer -ne $Directory.IsPresent)) {
        throw "Unexpected file type or reparse point at $Path"
    }
}

$executables = @('Mercury.exe','Mercury-Dev.exe') | Where-Object {
    Test-Path -LiteralPath (Join-Path $PSScriptRoot $_) -PathType Leaf
}
if (@($executables).Count -ne 1) {
    throw 'Extract exactly one Mercury package into an empty directory first.'
}
$executable = [string]$executables
$product = if ($executable -eq 'Mercury-Dev.exe') { 'Mercury Dev' } else { 'Mercury' }
Assert-MercuryPath $PSScriptRoot -Directory
Assert-MercuryPath (Join-Path $PSScriptRoot $executable)
$image = Get-Item -LiteralPath (Join-Path $PSScriptRoot $executable)
if ($image.VersionInfo.ProductName -ne $product) {
    throw 'Executable name and product identity do not match.'
}
$destination = Join-Path $env:LOCALAPPDATA "Programs\$product"
$names = @($executable,'peer_connection_windows.dll','vcruntime140.dll')
$running = Get-Process -Name $image.BaseName -ErrorAction SilentlyContinue | Where-Object {
    # Keep other portable copies intact. This also covers an updater running
    # from a backup inside the installation we are about to modify.
    -not $_.Path -or $_.Path.StartsWith("$destination\", [StringComparison]::OrdinalIgnoreCase)
}
if ($running) {
    throw "Exit $product from the system tray before updating or rolling back."
}
Assert-MercuryPath (Split-Path -Parent $destination) -Directory -Optional
Assert-MercuryPath $destination -Directory -Optional
foreach ($name in $names) {
    Assert-MercuryPath (Join-Path $destination $name) -Optional
    if (-not $Rollback) { Assert-MercuryPath (Join-Path $PSScriptRoot $name) }
}
if ($Rollback) {
    $backup = Get-ChildItem -LiteralPath $destination -Directory -ErrorAction SilentlyContinue |
        Where-Object Name -like 'backup-*' | Sort-Object CreationTimeUtc -Descending | Select-Object -First 1
    if (-not $backup) { throw 'No prior Mercury installation backup is available.' }
    Assert-MercuryPath $backup.FullName -Directory
    foreach ($name in $names) {
        $source = Join-Path $backup.FullName $name
        Assert-MercuryPath $source
    }
    if ((Get-Item -LiteralPath (Join-Path $backup.FullName $executable)).VersionInfo.ProductName -ne $product) {
        throw 'Backup executable and product identity do not match.'
    }
    foreach ($name in $names) {
        Copy-Item -LiteralPath (Join-Path $backup.FullName $name) -Destination (Join-Path $destination $name) -Force
    }
} else {
    New-Item -ItemType Directory -Force -Path $destination | Out-Null
    Assert-MercuryPath $destination -Directory
    if (Test-Path -LiteralPath (Join-Path $destination $executable)) {
        $backupPath = Join-Path $destination ('backup-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss-fff'))
        New-Item -ItemType Directory -Path $backupPath | Out-Null
        Assert-MercuryPath $backupPath -Directory
        foreach ($name in $names) {
            Assert-MercuryPath (Join-Path $backupPath $name) -Optional
            $old = Join-Path $destination $name
            if (Test-Path -LiteralPath $old) { Copy-Item -LiteralPath $old -Destination $backupPath }
        }
    }
    foreach ($name in $names) {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination (Join-Path $destination $name) -Force
    }
}
$shell = New-Object -ComObject WScript.Shell
$programs = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
New-Item -ItemType Directory -Force -Path $programs | Out-Null
Assert-MercuryPath (Join-Path $programs "$product.lnk") -Optional
$shortcut = $shell.CreateShortcut((Join-Path $programs "$product.lnk"))
$shortcut.TargetPath = Join-Path $destination $executable
$shortcut.WorkingDirectory = $destination
$shortcut.IconLocation = $shortcut.TargetPath
$shortcut.Save()
Write-Output "${product}: $destination"
