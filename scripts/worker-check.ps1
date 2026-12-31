#requires -Version 5.1
<#
.SYNOPSIS
    Verify the BlakeVoiceX Worker crate: host tests, wasm32 check and release build.

.DESCRIPTION
    Prepends w64devkit to PATH when present (same convention as scripts/check.ps1) and
    checks that the release wasm artifact was produced. This script does not install
    worker-build or wrangler and does not deploy anything.

.PARAMETER SkipRelease
    Skip the release wasm build and artifact check.
#>
param(
    [switch]$SkipRelease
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
    Invoke-Step "Worker host tests (pure modules)" { cargo test -p blakevoicex-worker }
    Invoke-Step "Worker wasm32 check" { cargo check -p blakevoicex-worker --target wasm32-unknown-unknown }

    if (-not $SkipRelease) {
        Invoke-Step "Worker wasm32 release build" {
            cargo build -p blakevoicex-worker --target wasm32-unknown-unknown --release
        }
        $wasm = Join-Path $root "target\wasm32-unknown-unknown\release\blakevoicex_worker.wasm"
        if (-not (Test-Path $wasm)) {
            throw "Release build finished but $wasm is missing."
        }
        $item = Get-Item $wasm
        Write-Host ("Wasm artifact: {0} ({1:N0} bytes)" -f $item.FullName, $item.Length) -ForegroundColor Green
    }

    Write-Host ""
    Write-Host "Worker checks passed." -ForegroundColor Green
}
finally {
    Pop-Location
}
