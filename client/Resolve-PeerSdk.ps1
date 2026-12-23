# Locate the pinned Git checkout used by the Tauri client.
$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot 'src-tauri/Cargo.toml'
$json = cargo +nightly metadata --locked --format-version 1 --manifest-path $manifest --filter-platform x86_64-pc-windows-msvc
if ($LASTEXITCODE) { throw 'Could not resolve peer-connection with Cargo.' }
$runtime = ($json | ConvertFrom-Json).packages | Where-Object name -eq 'peer-runtime'
if (!$runtime.manifest_path) { throw 'Missing peer-runtime in Cargo metadata.' }
(Get-Item -LiteralPath $runtime.manifest_path).Directory.Parent.Parent.FullName
