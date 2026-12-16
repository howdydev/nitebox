# Downloads the pinned shinchiro libmpv dev archive, verifies its SHA-256,
# extracts it and generates the MSVC import library `mpv.lib`.
# Needs 7-Zip and the MSVC tools (dumpbin, lib) on PATH, e.g. from a
# "Developer PowerShell for VS" or the ilammy/msvc-dev-cmd action.
# Usage: fetch-libmpv.ps1 -Dest <empty or existing folder>
# Keep the pin in sync with third_party/README.md.
param([Parameter(Mandatory)] [string] $Dest)
$ErrorActionPreference = 'Stop'

$Tag = '20261210'
$Archive = "mpv-dev-x86_64-$Tag-git-afd386480c.7z"
$Sha256 = '9f7cb0c52e4e1297aa5ab2e33fe59273b81646a8d93b9361042d8d4c875d3af5'
$Url = "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/$Tag/$Archive"

New-Item -ItemType Directory -Force -Path $Dest | Out-Null
$Dest = (Resolve-Path $Dest).Path
if ((Test-Path "$Dest\mpv.lib") -and (Test-Path "$Dest\libmpv-2.dll")) {
    Write-Host "libmpv already present in $Dest"
    exit 0
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) "libmpv-$Tag"
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$file = Join-Path $tmp $Archive
Write-Host "Downloading $Url"
Invoke-WebRequest -Uri $Url -OutFile $file -UseBasicParsing
$actual = (Get-FileHash -Algorithm SHA256 $file).Hash.ToLower()
if ($actual -ne $Sha256) { throw "SHA-256 mismatch for ${Archive}: got $actual, expected $Sha256" }

& 7z x -y "-o$Dest" $file | Out-Null
if ($LASTEXITCODE -ne 0) { throw "7z failed ($LASTEXITCODE)" }

Push-Location $Dest
try {
    $exports = & dumpbin /exports libmpv-2.dll
    if ($LASTEXITCODE -ne 0) { throw "dumpbin failed ($LASTEXITCODE)" }
    # Export table rows look like: "  ordinal hint RVA name"
    $names = $exports | ForEach-Object {
        if ($_ -match '^\s+\d+\s+[0-9A-Fa-f]+\s+[0-9A-Fa-f]+\s+(\S+)') { $Matches[1] }
    }
    if (-not ($names -contains 'mpv_create')) { throw 'mpv_create not found in libmpv-2.dll exports' }
    @('LIBRARY libmpv-2.dll', 'EXPORTS') + $names | Set-Content -Encoding ascii mpv.def
    & lib /nologo /def:mpv.def /machine:x64 /out:mpv.lib | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "lib failed ($LASTEXITCODE)" }
    Write-Host "Generated mpv.lib with $($names.Count) exports in $Dest"
} finally {
    Pop-Location
}
