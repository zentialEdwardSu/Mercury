param(
    [string]$Zig = (Join-Path $PSScriptRoot '../.local/cross/ziglang/zig.exe')
)
$ErrorActionPreference = 'Stop'
$Zig = (Resolve-Path -LiteralPath $Zig).Path
$zigVersion = & $Zig version
if ($LASTEXITCODE -ne 0 -or $zigVersion -ne '0.15.2') { throw 'This build requires Zig 0.15.2' }
$commit = '7aba3a4137c432ab4329de16467f8f50143783ac'
$archiveHash = '7802444CF63BAF451512F36DC8CF54C92602F31522D0DCBDBDF11B74D45E7922'
$cache = Join-Path $PSScriptRoot '.deps'
$build = Join-Path $PSScriptRoot '.build'
$archive = Join-Path $cache "jxrlib-$commit.tar.gz"
New-Item -ItemType Directory -Force -Path $cache,$build | Out-Null
if (-not (Test-Path -LiteralPath $archive -PathType Leaf)) {
    $url = "https://codeload.github.com/mircomir/jxrlib/tar.gz/$commit"
    $partial = "$archive.part"
    & curl.exe -fL --retry 2 $url -o $partial
    if ($LASTEXITCODE -ne 0) { throw 'jxrlib source download failed' }
    if ((Get-FileHash -LiteralPath $partial -Algorithm SHA256).Hash -ne $archiveHash) { throw 'jxrlib download hash mismatch' }
    Move-Item -LiteralPath $partial -Destination $archive
}
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $archiveHash) {
    throw 'jxrlib source archive SHA-256 differs from the pinned release'
}
# Extract a fresh copy each time; do not silently reuse a modified source tree.
$work = Join-Path $build ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
& tar.exe -xzf $archive -C $work
if ($LASTEXITCODE -ne 0) { throw 'jxrlib source extraction failed' }
$src = Join-Path $work "jxrlib-$commit"
$files = @(
    'image/sys/adapthuff.c','image/sys/image.c','image/sys/strcodec.c',
    'image/sys/strPredQuant.c','image/sys/strTransform.c','image/sys/perfTimerANSI.c','image/sys/memory_lim.c',
    'image/decode/decode.c','image/decode/postprocess.c','image/decode/segdec.c',
    'image/decode/strdec.c','image/decode/strInvTransform.c','image/decode/strPredQuantDec.c','image/decode/JXRTranscode.c',
    'image/encode/encode.c','image/encode/segenc.c','image/encode/strenc.c',
    'image/encode/strFwdTransform.c','image/encode/strPredQuantEnc.c',
    'jxrgluelib/JXRGlue.c','jxrgluelib/JXRMeta.c','jxrgluelib/JXRGluePFC.c','jxrgluelib/JXRGlueJxr.c',
    'jxrtestlib/JXRTest.c','jxrtestlib/JXRTestBmp.c','jxrtestlib/JXRTestHdr.c',
    'jxrtestlib/JXRTestPnm.c','jxrtestlib/JXRTestTif.c','jxrtestlib/JXRTestYUV.c',
    'jxrencoderdecoder/JxrDecApp.c'
) | ForEach-Object { Join-Path $src $_ }
$flags = @(
    'cc','-target','arm-linux.4.9-musleabihf','-mcpu=cortex_a7',
    '-std=gnu11','-O2','-g0','-static','-s','-ffunction-sections','-fdata-sections',
    '-Wl,--gc-sections',('-ffile-prefix-map=' + $src + '=.'),'-D__ANSI__','-DNDEBUG','-DDISABLE_PERF_MEASUREMENT',
    '-I',$src,'-I',(Join-Path $src 'common/include'),'-I',(Join-Path $src 'image/sys'),
    '-I',(Join-Path $src 'jxrgluelib'),'-I',(Join-Path $src 'jxrtestlib')
)
$zigRoot = Split-Path -Parent $Zig
$env:ZIG_LOCAL_CACHE_DIR = Join-Path $build 'zig-cache'
$env:ZIG_GLOBAL_CACHE_DIR = Join-Path $build 'zig-global'
$output = Join-Path $work 'mercury-jxr'
& $Zig @flags @files '-lm' '-o' $output
if ($LASTEXITCODE -ne 0) { throw 'ARMv7 JPEG XR decoder build failed' }
# Inspect the ELF32 header directly so the Windows build enforces static armhf.
$elf = [System.IO.File]::ReadAllBytes($output)
if ($elf[0] -ne 127 -or $elf[1] -ne 69 -or $elf[2] -ne 76 -or $elf[3] -ne 70 -or
    $elf[4] -ne 1 -or $elf[5] -ne 1 -or [BitConverter]::ToUInt16($elf,18) -ne 40 -or
    ([BitConverter]::ToUInt32($elf,36) -band 0x400) -eq 0) {
    throw 'The result is not a little-endian ARM32 hard-float ELF'
}
$phoff = [BitConverter]::ToUInt32($elf,28)
$phsize = [BitConverter]::ToUInt16($elf,42)
$phcount = [BitConverter]::ToUInt16($elf,44)
for ($i = 0; $i -lt $phcount; $i++) {
    $kind = [BitConverter]::ToUInt32($elf,($phoff + $i * $phsize))
    if ($kind -in 2,3) { throw 'The ARM binary has a dynamic segment or loader' }
}
Copy-Item -LiteralPath $output -Destination (Join-Path $PSScriptRoot 'mercury-jxr') -Force
Copy-Item -LiteralPath (Join-Path $src 'LICENSE') -Destination (Join-Path $PSScriptRoot 'LICENSE.jxrlib') -Force
Copy-Item -LiteralPath (Join-Path $zigRoot 'LICENSE') -Destination (Join-Path $PSScriptRoot 'LICENSE.zig') -Force
Copy-Item -LiteralPath (Join-Path $zigRoot 'lib/libc/musl/COPYRIGHT') -Destination (Join-Path $PSScriptRoot 'LICENSE.musl') -Force
Write-Output "Zig $zigVersion"
Get-FileHash -LiteralPath (Join-Path $PSScriptRoot 'mercury-jxr') -Algorithm SHA256
