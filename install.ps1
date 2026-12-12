# AInum installer for Windows (PowerShell 5.1 or later).
#
#   powershell -ExecutionPolicy Bypass -File .\install.ps1 [-Version X.Y.Z] [-InstallDir DIR] [-Force] [-DryRun]
#
# Downloads the archive of the latest `ainum-v*` release of the repository (or of the version given),
# checks its SHA-256 against the `.sha256` file of the same release, and installs `ainum.exe` and
# `arce.exe` (the same program) into DIR (default %LOCALAPPDATA%\AInum\bin). Nothing is installed when
# the check fails. Running it again is safe: the same version is left alone (-Force installs it again).
#
# Download this file, read it, then run it. Do not pipe it from the network into Invoke-Expression.
#
# Environment:  AINUM_REPO=owner/name   the repository (default keusidan/AInum)
#               AINUM_BASE_URL=URL      take the files from URL/ainum-v<version>/ instead of GitHub
#                                       (a mirror, or a test; needs -Version)

[CmdletBinding()]
param(
    [string]$Version = '',
    [string]$InstallDir = '',
    [string]$Repo = '',
    [switch]$Force,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest is much faster without the progress bar

# Windows PowerShell 5.1 may not offer TLS 1.2 by default; GitHub requires it.
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch { }

if (-not $Repo) { $Repo = if ($env:AINUM_REPO) { $env:AINUM_REPO } else { 'keusidan/AInum' } }
$BaseUrl = $env:AINUM_BASE_URL

if ($Repo -notmatch '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$') { throw "-Repo (AINUM_REPO) must look like owner/name, not '$Repo'" }

$Version = $Version.TrimStart('v')
if ($Version -and $Version -notmatch '^\d+\.\d+\.\d+$') { throw "'$Version' is not a version like 0.1.0" }

if (-not $InstallDir) {
    if (-not $env:LOCALAPPDATA) { throw 'LOCALAPPDATA is not set; give -InstallDir' }
    $InstallDir = Join-Path $env:LOCALAPPDATA 'AInum\bin'
}

# ---- what this machine is -----------------------------------------------------------------------

# $IsWindows exists only in PowerShell 6 and later; Windows PowerShell 5.1 runs on Windows only.
if ((Test-Path variable:IsWindows) -and -not $IsWindows) {
    throw 'this script is for Windows (macOS and Linux: install.sh)'
}
$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
switch ($arch) {
    'X64'   { }
    'Arm64' { Write-Host 'note: Windows on ARM runs the x86_64 build through emulation' }
    default { throw "unsupported architecture '$arch' (only x86_64 is released for Windows)" }
}

# ---- helpers ------------------------------------------------------------------------------------

function Get-LatestVersion {
    $found = @()
    for ($page = 1; $page -le 5; $page++) {
        try {
            $releases = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/$Repo/releases?per_page=100&page=$page" `
                -Headers @{ 'User-Agent' = 'ainum-install'; 'Accept' = 'application/vnd.github+json' }
        } catch {
            throw "cannot read the releases of $Repo (no network, or the repository has none): $($_.Exception.Message)"
        }
        $list = @($releases)
        $found += @($list | Where-Object { -not $_.draft -and $_.tag_name -match '^ainum-v\d+\.\d+\.\d+$' } | ForEach-Object { [version]$_.tag_name.Substring(7) })
        if ($found.Count -gt 0 -or $list.Count -lt 100) { break }
    }
    if ($found.Count -eq 0) { throw "$Repo has no ainum-v* release yet" }
    ($found | Sort-Object | Select-Object -Last 1).ToString()
}

# The hash for $Asset from a .sha256 file: "<64 hex>  <name>" (sha256sum format) or just the hash.
function Get-ExpectedHash([string]$Text, [string]$Asset) {
    foreach ($line in ($Text -split "`n")) {
        $l = $line.Trim()
        if ($l -match '^([0-9A-Fa-f]{64})(?:\s+\*?(.+))?$') {
            if (-not $Matches[2] -or $Matches[2].Trim() -eq $Asset) { return $Matches[1].ToLower() }
        }
    }
    throw "the checksum file has no SHA-256 for $Asset"
}

# Puts $Src at $Dst. A running .exe cannot be overwritten but can be renamed, so the old file steps aside first.
function Install-File([string]$Src, [string]$Dst) {
    $new = "$Dst.new"
    $old = "$Dst.old"
    Copy-Item -LiteralPath $Src -Destination $new -Force
    Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
    $hadOld = Test-Path -LiteralPath $Dst
    try {
        if ($hadOld) { Move-Item -LiteralPath $Dst -Destination $old -Force }
        Move-Item -LiteralPath $new -Destination $Dst -Force
    } catch {
        if ($hadOld -and (Test-Path -LiteralPath $old) -and -not (Test-Path -LiteralPath $Dst)) { Move-Item -LiteralPath $old -Destination $Dst -Force }
        Remove-Item -LiteralPath $new -Force -ErrorAction SilentlyContinue
        throw "cannot replace ${Dst}: $($_.Exception.Message)"
    }
    Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue   # may fail while it still runs; the next install removes it
}

# ---- which version ------------------------------------------------------------------------------

if (-not $Version) {
    if ($BaseUrl) { throw 'AINUM_BASE_URL needs -Version' }
    $Version = Get-LatestVersion
}

$Tag = "ainum-v$Version"
$Pkg = "ainum-v$Version-windows-x86_64"
$Asset = "$Pkg.zip"
$UrlDir = if ($BaseUrl) { $BaseUrl.TrimEnd('/') + "/$Tag" } else { "https://github.com/$Repo/releases/download/$Tag" }
if (-not $BaseUrl -and $UrlDir -notmatch '^https://') { throw 'refusing to download over anything but https' }

Write-Host "AInum $Version for windows x86_64  ->  $InstallDir"

if ($DryRun) {
    Write-Host "dry run: would download $UrlDir/$Asset"
    Write-Host "dry run: would check it against $UrlDir/$Asset.sha256"
    Write-Host "dry run: would install ainum.exe and arce.exe into $InstallDir"
    return
}

$ainumExe = Join-Path $InstallDir 'ainum.exe'
$arceExe = Join-Path $InstallDir 'arce.exe'
if (-not $Force -and (Test-Path -LiteralPath $ainumExe) -and (Test-Path -LiteralPath $arceExe)) {
    $have = ''
    try { $have = (& $ainumExe --version 2>$null | Select-Object -First 1) } catch { }
    if ($have -eq "ainum $Version") {
        Write-Host "ainum $Version is already installed in $InstallDir (-Force installs it again)"
        return
    }
}

# ---- download, check, install -------------------------------------------------------------------

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("ainum-install-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $zip = Join-Path $tmp $Asset
    Write-Host "downloading $Asset"
    try {
        Invoke-WebRequest -UseBasicParsing -Uri "$UrlDir/$Asset" -OutFile $zip -Headers @{ 'User-Agent' = 'ainum-install' }
    } catch {
        throw "cannot download $UrlDir/$Asset (is there a release for Windows?): $($_.Exception.Message)"
    }
    # to a file: GitHub serves .sha256 as application/octet-stream, which Invoke-WebRequest returns as bytes
    $sumFile = Join-Path $tmp "$Asset.sha256"
    try {
        Invoke-WebRequest -UseBasicParsing -Uri "$UrlDir/$Asset.sha256" -OutFile $sumFile -Headers @{ 'User-Agent' = 'ainum-install' }
    } catch {
        throw "cannot download $UrlDir/$Asset.sha256: $($_.Exception.Message)"
    }
    $expected = Get-ExpectedHash (Get-Content -LiteralPath $sumFile -Raw) $Asset
    $actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $expected) {
        throw "SHA-256 does not match: expected $expected, got $actual. The download is not what was released; nothing was installed."
    }
    Write-Host "SHA-256 checked: $actual"

    $x = Join-Path $tmp 'x'
    Expand-Archive -LiteralPath $zip -DestinationPath $x -Force
    $srcAinum = Join-Path $x "$Pkg\ainum.exe"
    $srcArce = Join-Path $x "$Pkg\arce.exe"
    if (-not ((Test-Path -LiteralPath $srcAinum) -and (Test-Path -LiteralPath $srcArce))) {
        throw "the archive does not hold $Pkg\ainum.exe and $Pkg\arce.exe"
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Install-File $srcAinum $ainumExe
    Install-File $srcArce $arceExe
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

$got = ''
try { $got = (& $ainumExe --version 2>$null | Select-Object -First 1) } catch { }
if ($got -ne "ainum $Version") { throw "installed, but '$ainumExe --version' says '$got' instead of 'ainum $Version'" }
Write-Host "installed: $ainumExe and $arceExe ($got)"

# ---- PATH ---------------------------------------------------------------------------------------

$onPath = @($env:Path -split ';' | Where-Object { $_ }) | Where-Object { $_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\') }
if (-not $onPath) {
    Write-Host ''
    Write-Host "$InstallDir is not on your PATH. To add it for your user (then open a new terminal):"
    Write-Host "    [Environment]::SetEnvironmentVariable('Path', '$InstallDir;' + [Environment]::GetEnvironmentVariable('Path', 'User'), 'User')"
}
Write-Host ''
Write-Host "Next: run 'ainum' (the same commands as 'arce'), 'ainum doctor', 'ainum update --check'."
