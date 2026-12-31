#requires -Version 5.1
<#
.SYNOPSIS
    Run the local BlakeVoiceX verification suite.

.DESCRIPTION
    On this machine the default Rust toolchain is stable-x86_64-pc-windows-gnu. Its C linker
    helpers live in w64devkit, so this script prepends that folder to PATH before calling Cargo.
    On other machines (or CI with MSVC) that folder simply does not exist and PATH is untouched.

.PARAMETER Quick
    Skip the release build and the wasm Worker build; only run tests, checks and fmt.

.PARAMETER SkipWorker
    Skip the Worker wasm32 check (for example when the wasm target is not installed).
#>
param(
    [switch]$Quick,
    [switch]$SkipWorker
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root

$w64 = Join-Path $env:LOCALAPPDATA "w64devkit\bin"
if (Test-Path $w64) {
    $env:PATH = "$w64;$env:PATH"
}

function Invoke-Step {
    param([string]$Name, [scriptblock]$Action)
    Write-Host ""
    Write-Host "==> $Name" -ForegroundColor Cyan
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "Step failed ($LASTEXITCODE): $Name"
    }
}

try {
    Invoke-Step "Format check" { cargo fmt --all -- --check }
    Invoke-Step "Protocol tests" { cargo test -p blakevoicex-protocol }
    Invoke-Step "Client core tests" { cargo test -p blakevoicex-client-core }
    Invoke-Step "Client check" { cargo check -p blakevoicex-client }

    if (-not $SkipWorker) {
        Invoke-Step "Worker wasm check" { cargo check -p blakevoicex-worker --target wasm32-unknown-unknown }
    }

    if (-not $Quick) {
        Invoke-Step "Client release build" { cargo build -p blakevoicex-client --release }
    }

    Write-Host ""
    Write-Host "All checks passed." -ForegroundColor Green
}
finally {
    Pop-Location
}
