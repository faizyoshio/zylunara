<#
.SYNOPSIS
  Build (unless -SkipBuild) and package a Zylunara Windows release payload.

.DESCRIPTION
  Assembles dist\zylunara-<Version>-win64\ with the four binaries
  (zylunara.exe, zylunara-files.exe, zylunara-apps.exe, zylunara-updater.exe)
  plus LICENSE-MIT, LICENSE-APACHE, README.md, CHANGELOG.md, zips it to
  dist\zylunara-<Version>-win64.zip, and writes dist\SHA256SUMS.txt.

  The payload folder is also what installer\zylunara.nsi consumes:
      .\scripts\package.ps1
      makensis installer\zylunara.nsi
  If dist\zylunara-<Version>-setup.exe already exists when this runs, its
  hash is included in SHA256SUMS.txt too. The release workflow re-runs the
  checksum step after building/signing the installer, so the published
  SHA256SUMS.txt always covers the final assets.

  -SkipBuild exists for the release workflow: it builds, signs the exes in
  target\release, then packages with -SkipBuild so the zip contains the
  signed binaries instead of rebuilding over them.

.EXAMPLE
  .\scripts\package.ps1
  .\scripts\package.ps1 -Version 0.18.0 -SkipBuild
#>
[CmdletBinding()]
param(
    [string]$Version = "0.18.0",
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$Binaries = @("zylunara.exe", "zylunara-files.exe", "zylunara-apps.exe", "zylunara-updater.exe")
$Docs = @("LICENSE-MIT", "LICENSE-APACHE", "README.md", "CHANGELOG.md")
$ReleaseDir = Join-Path $RepoRoot "target\release"
$DistDir = Join-Path $RepoRoot "dist"
$PayloadName = "zylunara-$Version-win64"
$PayloadDir = Join-Path $DistDir $PayloadName
$ZipPath = Join-Path $DistDir "$PayloadName.zip"
$SetupPath = Join-Path $DistDir "zylunara-$Version-setup.exe"
$SumsPath = Join-Path $DistDir "SHA256SUMS.txt"

Push-Location $RepoRoot
try {
    if (-not $SkipBuild) {
        Write-Host "Building release workspace binaries (cargo build --release --workspace)..."
        & cargo build --release --workspace
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release --workspace failed with exit code $LASTEXITCODE."
        }
    } else {
        Write-Host "Skipping build (-SkipBuild); packaging existing binaries from target\release."
    }

    $Missing = @()
    foreach ($Name in $Binaries) {
        if (-not (Test-Path -LiteralPath (Join-Path $ReleaseDir $Name))) {
            $Missing += "target\release\$Name"
        }
    }
    foreach ($Name in $Docs) {
        if (-not (Test-Path -LiteralPath (Join-Path $RepoRoot $Name))) {
            $Missing += $Name
        }
    }
    if ($Missing.Count -gt 0) {
        throw ("Missing files, cannot package:`n  " + ($Missing -join "`n  ") +
               "`nBuild first on Windows with: cargo build --release --workspace")
    }

    # Version probe: the shell must at least run and report its version.
    # A mismatch is a loud warning (maintainer gate), a crash is fatal.
    $Probe = & (Join-Path $ReleaseDir "zylunara.exe") --version
    if ($LASTEXITCODE -ne 0) {
        throw "zylunara.exe --version failed with exit code $LASTEXITCODE."
    }
    Write-Host "zylunara.exe --version -> $Probe"
    if ("$Probe" -notmatch [regex]::Escape($Version)) {
        Write-Warning "zylunara.exe --version does not mention $Version. Check the workspace version before releasing."
    }

    # Fresh payload folder. Guard the recursive delete to inside dist\.
    if (Test-Path -LiteralPath $PayloadDir) {
        $ResolvedPayload = (Resolve-Path -LiteralPath $PayloadDir).Path
        $ResolvedDist = (Resolve-Path -LiteralPath $DistDir).Path
        if (-not $ResolvedPayload.StartsWith($ResolvedDist)) {
            throw "Refusing to delete $ResolvedPayload (outside $ResolvedDist)."
        }
        Remove-Item -LiteralPath $PayloadDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $PayloadDir -Force | Out-Null

    foreach ($Name in $Binaries) {
        Copy-Item -LiteralPath (Join-Path $ReleaseDir $Name) -Destination $PayloadDir
    }
    foreach ($Name in $Docs) {
        Copy-Item -LiteralPath (Join-Path $RepoRoot $Name) -Destination $PayloadDir
    }
    Write-Host "Payload assembled: $PayloadDir"

    if (Test-Path -LiteralPath $ZipPath) {
        Remove-Item -LiteralPath $ZipPath -Force
    }
    Compress-Archive -Path $PayloadDir -DestinationPath $ZipPath
    Write-Host "Zip created: $ZipPath"

    $Assets = @($ZipPath)
    if (Test-Path -LiteralPath $SetupPath) {
        $Assets += $SetupPath
    }
    $Lines = foreach ($Asset in $Assets) {
        $Hash = (Get-FileHash -LiteralPath $Asset -Algorithm SHA256).Hash.ToLowerInvariant()
        "$Hash  $(Split-Path -Leaf $Asset)"
    }
    Set-Content -LiteralPath $SumsPath -Value $Lines -Encoding ascii
    Write-Host "Checksums written: $SumsPath"
    $Lines | ForEach-Object { Write-Host "  $_" }

    Write-Host ""
    Write-Host "Done. Next (optional): makensis installer\zylunara.nsi"
    Write-Host "Note: binaries are unsigned unless signed before packaging; expect a SmartScreen warning. See docs\RELEASING.md."
}
finally {
    Pop-Location
}
