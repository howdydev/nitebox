# Builds Nitebox in release mode and wraps it in a Windows installer:
# dist\Nitebox-Setup-<version>.exe
#
# Needs: Rust (MSVC toolchain), libmpv in MPV_DIR (see third_party/README.md)
# and Inno Setup 6 or later:  winget install JRSoftware.InnoSetup
#
# Usage, from anywhere:
#   powershell -ExecutionPolicy Bypass -File scripts\make-installer.ps1
# Options:
#   -MpvDir <folder>   libmpv folder (default: $env:MPV_DIR, else
#                      ..\media-player-deps\mpv next to the repo)
#   -SkipBuild         reuse target\release\nitebox.exe as it is
#   -Out <folder>      output folder (default: dist)
param(
    [string] $MpvDir,
    [switch] $SkipBuild,
    [string] $Out = 'dist'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'  # Invoke-WebRequest is slow with it

$repo = Split-Path -Parent $PSScriptRoot
Push-Location $repo
try {
    if (-not $MpvDir) {
        $MpvDir = if ($env:MPV_DIR) { $env:MPV_DIR } else { Join-Path (Split-Path -Parent $repo) 'media-player-deps\mpv' }
    }
    if (-not (Test-Path (Join-Path $MpvDir 'libmpv-2.dll'))) {
        throw "libmpv-2.dll not found in '$MpvDir'. Pass -MpvDir or set MPV_DIR (see third_party/README.md)."
    }
    $MpvDir = (Resolve-Path $MpvDir).Path
    $env:MPV_DIR = $MpvDir

    # Inno Setup compiler: PATH, then the usual install folders.
    $iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
    if (-not $iscc) {
        $roots = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, (Join-Path $env:LOCALAPPDATA 'Programs')) | Where-Object { $_ }
        $iscc = $roots | ForEach-Object { Get-ChildItem -Path $_ -Filter 'Inno Setup*' -Directory -ErrorAction SilentlyContinue } |
            Sort-Object Name -Descending | ForEach-Object { Join-Path $_.FullName 'ISCC.exe' } |
            Where-Object { Test-Path $_ } | Select-Object -First 1
    }
    if (-not $iscc) {
        throw "Inno Setup not found. Install it with:  winget install JRSoftware.InnoSetup"
    }

    if (-not $SkipBuild) {
        Write-Host '==> cargo build --release -p app-desktop' -ForegroundColor Cyan
        cargo build --release -p app-desktop --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    }
    if (-not (Test-Path 'target\release\nitebox.exe')) { throw 'target\release\nitebox.exe is missing; run without -SkipBuild' }

    $version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages |
        Where-Object name -eq 'app-desktop' | Select-Object -ExpandProperty version

    Write-Host '==> Staging files' -ForegroundColor Cyan
    New-Item -ItemType Directory -Force -Path $Out | Out-Null
    $stage = & "$repo\.github\scripts\package-windows.ps1" -MpvDir $MpvDir -Out $Out -Name 'installer-stage' -NoZip
    $stage = @($stage)[-1]

    # Microsoft's VC++ 2015-2022 x64 runtime, bundled and run only if missing.
    $cache = Join-Path $repo 'target\installer-cache'
    $redist = Join-Path $cache 'vc_redist.x64.exe'
    if (-not (Test-Path $redist)) {
        Write-Host '==> Downloading vc_redist.x64.exe' -ForegroundColor Cyan
        New-Item -ItemType Directory -Force -Path $cache | Out-Null
        Invoke-WebRequest -UseBasicParsing 'https://aka.ms/vs/17/release/vc_redist.x64.exe' -OutFile "$redist.part"
        $sig = Get-AuthenticodeSignature "$redist.part"
        if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {
            Remove-Item "$redist.part"
            throw "vc_redist.x64.exe is not signed by Microsoft ($($sig.Status))"
        }
        Move-Item "$redist.part" $redist
    }

    Write-Host "==> Building installer with $iscc" -ForegroundColor Cyan
    $outAbs = (Resolve-Path $Out).Path
    & $iscc /Q "/DAppVersion=$version" "/DStageDir=$stage" "/DVcRedist=$redist" "/DOutDir=$outAbs" "$repo\installer\nitebox.iss"
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)" }

    $setup = Join-Path $outAbs "Nitebox-Setup-$version.exe"
    Write-Host "Done: $setup" -ForegroundColor Green
    if ($env:GITHUB_OUTPUT) { "setup=$setup" | Out-File -Append -Encoding utf8 $env:GITHUB_OUTPUT }
}
finally {
    Pop-Location
}
