# unified v0.1 - build the Windows binary + NSIS installer.
#
# STATUS: the x86_64-pc-windows-gnu release binary AND the NSIS setup
# are proven built on Linux (zig cc + makensis).
# and live in dist\windows\. This script's native mingw path is NOT yet
# proven on real Windows, and neither is installing/running/uninstalling
# the setup there - that proof is still pending on the owner's machine.
# The setup is unsigned (SmartScreen may warn). Prerequisites:
#   rustup target add x86_64-pc-windows-gnu
#   mingw-w64 (x86_64-w64-mingw32-gcc on PATH) - needed to link and to
#     compile C dependencies such as ring
#   NSIS (makensis on PATH)
# The NSIS setup also installs webchat\ (English web-chat assets),
# LICENSE-MIT, LICENSE-APACHE,
# THIRD-PARTY-NOTICES.md and OFL.txt (bundled Liberation Sans licence);
# this script verifies those inputs exist before running makensis.
# Outputs (all in dist\windows\): unified.exe,
#          unified-v0.1-windows-x86_64-setup.exe and SHA256SUMS.txt
#          (SHA256 of BOTH files, sha256sum -c compatible).
# After building: install on real Windows, run unified.exe doctor, check
# the gateway health endpoint, then uninstall and verify nothing remains
# (install folder, Start Menu shortcuts, registry keys) before release.
# NOTE: the ali-studio media crate is vendored in-repo at crates/ali-studio
# (crates/media depends on ../ali-studio), so no sibling tree is needed.
# Like the Linux packagers, the media crate builds unoptimized by default
# (it OOMs optimized in small environments; the proven dist\windows binary
# was built that way). Set UNIFIED_LOW_MEMORY=0 for full optimization.

$ErrorActionPreference = "Stop"
$Version = "v0.1"
$RepoDir = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$DistDir = Join-Path $RepoDir "dist"
$WinDistDir = Join-Path $DistDir "windows"
$Exe = Join-Path $RepoDir "target\x86_64-pc-windows-gnu\release\unified.exe"
$Setup = Join-Path $WinDistDir "unified-$Version-windows-x86_64-setup.exe"

function Require-Tool($Name, $Hint) {
    if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) {
        Write-Error "$Name not found on PATH. $Hint"
        exit 1
    }
}

Require-Tool "cargo" "Install Rust from https://rustup.rs"
Require-Tool "x86_64-w64-mingw32-gcc" "Install mingw-w64 and add its bin folder to PATH."
Require-Tool "makensis" "Install NSIS and add its folder to PATH."

$Targets = rustup target list --installed
if ($Targets -notcontains "x86_64-pc-windows-gnu") {
    Write-Host "Adding Rust target x86_64-pc-windows-gnu ..."
    rustup target add x86_64-pc-windows-gnu
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

Write-Host "Building unified $Version for Windows (release) ..."
Push-Location $RepoDir
try {
    $env:CARGO_BUILD_JOBS = "2"
    # Pin the mingw tools explicitly so ring's C build and the final
    # link use the same compiler even if another gcc is on PATH.
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = "x86_64-w64-mingw32-gcc"
    $env:CC_x86_64_pc_windows_gnu = "x86_64-w64-mingw32-gcc"
    $env:CXX_x86_64_pc_windows_gnu = "x86_64-w64-mingw32-gcc"
    $env:AR_x86_64_pc_windows_gnu = "x86_64-w64-mingw32-ar"
    if ($env:UNIFIED_LOW_MEMORY -eq "0") {
        cargo build --release --locked -p unified --target x86_64-pc-windows-gnu
    } else {
        Write-Host "Low-memory build: ali-studio media crate unoptimized (UNIFIED_LOW_MEMORY=0 for full optimization)."
        cargo build --release --locked -p unified --target x86_64-pc-windows-gnu `
            --config 'profile.release.package.ali-studio.opt-level=0' `
            --config 'profile.release.package.ali-studio.codegen-units=256'
    }
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}
if (-not (Test-Path $Exe)) {
    Write-Error "Windows binary not found: $Exe"
    exit 1
}

# Sanity: a real PE executable starts with the MZ magic.
$Magic = [System.IO.File]::ReadAllBytes($Exe)[0..1]
if ($Magic[0] -ne 0x4D -or $Magic[1] -ne 0x5A) {
    Write-Error "Built file is not a PE executable (no MZ magic): $Exe"
    exit 1
}

New-Item -ItemType Directory -Force $WinDistDir | Out-Null
Copy-Item $Exe (Join-Path $WinDistDir "unified.exe") -Force
Write-Host "Binary:    $WinDistDir\unified.exe"

foreach ($LicenceFile in @("LICENSE-MIT", "LICENSE-APACHE",
        "THIRD-PARTY-NOTICES.md", "crates\ali-studio\assets\OFL.txt",
        "webchat\index.html", "webchat\style.css", "webchat\logic.js",
        "webchat\app.js", "webchat\README.md")) {
    if (-not (Test-Path (Join-Path $RepoDir $LicenceFile))) {
        Write-Error "Licence/notice file not found: $LicenceFile"
        exit 1
    }
}

Write-Host "Building NSIS installer ..."
# unified.nsi packages dist\windows\unified.exe (the checksummed file
# copied above) and writes the setup next to it in dist\windows\.
makensis (Join-Path $PSScriptRoot "unified.nsi")
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
if (-not (Test-Path $Setup)) {
    Write-Error "NSIS installer not found where expected: $Setup"
    exit 1
}

# Checksums for BOTH artifacts, written only after both exist so the
# file never lists a stale or missing setup hash.
$ExeHash = (Get-FileHash (Join-Path $WinDistDir "unified.exe") -Algorithm SHA256).Hash.ToLower()
$SetupHash = (Get-FileHash $Setup -Algorithm SHA256).Hash.ToLower()
@("$ExeHash  unified.exe",
  "$SetupHash  unified-$Version-windows-x86_64-setup.exe") |
    Set-Content -Encoding ascii (Join-Path $WinDistDir "SHA256SUMS.txt")
Write-Host "SHA256:    $ExeHash  unified.exe"
Write-Host "SHA256:    $SetupHash  unified-$Version-windows-x86_64-setup.exe"

Write-Host "Installer: $Setup"
Write-Host "Size:      $((Get-Item $Setup).Length) bytes"
Write-Host "Binary:    $((Get-Item $Exe).Length) bytes"
Write-Host "Next: prove it on real Windows (install, doctor, health, complete uninstall)."
