# Builds the release executables and the installer: dist\devstack-setup-<version>.exe
# Usage (from the repo root):  powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
param(
    [ValidatePattern('^[A-Fa-f0-9]{40}$')]
    [string]$SigningThumbprint
)
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.+)"').Matches[0].Groups[1].Value
Write-Host "Building devstack $version" -ForegroundColor Cyan

function Set-DevstackSignature([string]$Artifact) {
    if (-not $SigningThumbprint) { return }
    $signature = Set-AuthenticodeSignature -LiteralPath $Artifact -Certificate $signingCertificate -HashAlgorithm SHA256
    if ($signature.Status -ne 'Valid') { throw "Signing failed for $Artifact. $($signature.StatusMessage)" }
}

if ($SigningThumbprint) {
    $signingCertificate = Get-Item -LiteralPath "Cert:\CurrentUser\My\$SigningThumbprint"
    if (-not $signingCertificate.HasPrivateKey) { throw "The signing certificate requires a private key." }
}

cargo fmt --all -- --check
if ($LASTEXITCODE -ne 0) { throw "formatting check failed" }
cargo clippy --all-targets --locked -- -D warnings
if ($LASTEXITCODE -ne 0) { throw "Clippy failed" }
cargo test --release --locked
if ($LASTEXITCODE -ne 0) { throw "tests failed" }
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

Set-DevstackSignature "target\release\devstack.exe"
Set-DevstackSignature "target\release\ds.exe"

$iscc = @(
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 is required. Install it before running the release script." }

New-Item -ItemType Directory -Force dist | Out-Null
& $iscc "/DAppVersion=$version" "/DSourceDir=..\target\release" installer\devstack.iss
if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }

Set-DevstackSignature "dist\devstack-setup-$version.exe"
& "$PSScriptRoot\package-release.ps1" -Version $version
Get-ChildItem "dist\devstack-*$version*" | ForEach-Object {
    Write-Host ("Done: {0} ({1:N1} MB)" -f $_.FullName, ($_.Length / 1MB)) -ForegroundColor Green
}
