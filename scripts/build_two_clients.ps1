# Build BlakeVoiceX once (OOM-safe for 8 GB RAM + w64devkit) and produce two
# isolated executables so you can sign into two different Google accounts side-by-side.
#
# Usage (PowerShell 5.1):
#   .\scripts\build_two_clients.ps1
#   .\target\release\blakevoicex-account1.exe
#   .\target\release\blakevoicex-account2.exe

$ErrorActionPreference = "Stop"

$env:PATH = "$env:LOCALAPPDATA\w64devkit\bin;$env:PATH"
$env:CARGO_INCREMENTAL = "0"

Write-Host "Building blakevoicex-client (release, -j 1)..." -ForegroundColor Cyan
cargo build -p blakevoicex-client --release -j 1
if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed with exit code $LASTEXITCODE"
}

$src = Join-Path $PSScriptRoot "..\target\release\blakevoicex.exe"
$dst1 = Join-Path $PSScriptRoot "..\target\release\blakevoicex-account1.exe"
$dst2 = Join-Path $PSScriptRoot "..\target\release\blakevoicex-account2.exe"

Copy-Item -Force $src $dst1
Copy-Item -Force $src $dst2

$envSrc = Join-Path $PSScriptRoot "..\blakevoicex.env"
$envDst = Join-Path $PSScriptRoot "..\target\release\blakevoicex.env"
if (Test-Path $envSrc) {
    Copy-Item -Force $envSrc $envDst
    Write-Host "Copied blakevoicex.env next to both executables." -ForegroundColor Green
} else {
    Write-Host "NOTE: blakevoicex.env not found. Copy blakevoicex.env.example -> target\release\blakevoicex.env and fill in real Firebase/Cloudflare/Google/LiveKit values." -ForegroundColor Yellow
}

Write-Host ""
Write-Host "Ready:" -ForegroundColor Green
Write-Host "  $dst1  (profile: account1)"
Write-Host "  $dst2  (profile: account2)"
Write-Host "Each exe uses its own mutex, SQLite cache, logs, and Windows Credential Manager prefix."
