# Resolve the same Git checkout that Cargo uses for the Rust SDK.
$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot '../Cargo.toml'
$json = cargo +nightly metadata --locked --format-version 1 --manifest-path $manifest --filter-platform x86_64-pc-windows-msvc
if ($LASTEXITCODE) { throw 'Could not resolve peer-connection with Cargo.' }
$runtime = ($json | ConvertFrom-Json).packages | Where-Object name -eq 'peer-runtime'
if (!$runtime.manifest_path) { throw 'Missing peer-runtime in Cargo metadata.' }
(Get-Item -LiteralPath $runtime.manifest_path).Directory.Parent.Parent.FullName
