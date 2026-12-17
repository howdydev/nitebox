# Packages target/release/nitebox.exe with libmpv-2.dll and licence
# notices into <Out>/<name>.zip. Writes `name=<name>` to $GITHUB_OUTPUT.
# -NoZip only stages the files in <Out>/<name> (used by the installer);
# the script's output is then the stage folder's path.
param(
    [Parameter(Mandatory)] [string] $MpvDir,
    [string] $Out = 'dist',
    [string] $Name,
    [switch] $NoZip
)
$ErrorActionPreference = 'Stop'

$version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages |
    Where-Object name -eq 'app-desktop' | Select-Object -ExpandProperty version
$ref = if ($env:GITHUB_REF_TYPE -eq 'tag') { $env:GITHUB_REF_NAME } else { (git rev-parse --short HEAD).Trim() }
$name = if ($Name) { $Name } else { "nitebox-$version-$ref-windows-x64" }
$stage = Join-Path $Out $name
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $stage | Out-Null

Copy-Item target/release/nitebox.exe (Join-Path $stage 'nitebox.exe')
$dll = Join-Path $MpvDir 'libmpv-2.dll'
if (-not (Test-Path $dll)) { throw "libmpv-2.dll not found in $MpvDir (set MPV_DIR)" }
Copy-Item $dll $stage
Copy-Item LICENSE (Join-Path $stage 'LICENSE.txt')
if (Test-Path app-config.example.toml) { Copy-Item app-config.example.toml $stage }

# Third-party notices: libmpv plus every Rust crate linked into the app.
$meta = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
$lines = @(
    'Third-party software in this package',
    '====================================',
    '',
    'libmpv-2.dll: mpv (https://mpv.io), built by shinchiro/mpv-winbuild-cmake',
    '  release 20261210, https://github.com/shinchiro/mpv-winbuild-cmake/releases/tag/20261210',
    '  Licence: GPL-2.0-or-later (includes FFmpeg and other libraries under GPL/LGPL).',
    '  Source: https://github.com/mpv-player/mpv and the build recipe above.',
    '',
    'Slint (UI toolkit, https://slint.dev): used under its GPL-3.0-only option.',
    '',
    'Rust crates (name version: licence, source):',
    ''
)
$lines += $meta.packages | Where-Object { $_.source } | Sort-Object name, version | ForEach-Object {
    $lic = if ($_.license) { $_.license } else { 'see crate' }
    $src = if ($_.repository) { $_.repository } else { "https://crates.io/crates/$($_.name)" }
    "$($_.name) $($_.version): $lic, $src"
}
$lines | Set-Content -Encoding utf8 (Join-Path $stage 'THIRD-PARTY-NOTICES.txt')

if ($NoZip) {
    Write-Host "Staged $stage"
    return (Resolve-Path $stage).Path
}

$zip = Join-Path $Out "$name.zip"
Remove-Item -Force $zip -ErrorAction SilentlyContinue
Compress-Archive -Path "$stage\*" -DestinationPath $zip
Write-Host "Packaged $zip"
if ($env:GITHUB_OUTPUT) { "name=$name" | Out-File -Append -Encoding utf8 $env:GITHUB_OUTPUT }
