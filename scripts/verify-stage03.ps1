# Offline release acceptance. No API key or external model is required or used.
# The Rust black-box harness owns each temporary loopback server and starts
# Cargo's release CARGO_BIN_EXE_aries-audit with a clean, synthetic environment.
Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    . .\scripts\dev-env.ps1
    foreach ($smoke in 'smoke-stage03.ps1', 'smoke-stage03-deepseek.ps1') {
        powershell -NoProfile -NonInteractive -File (Join-Path $PSScriptRoot $smoke)
        if ($LASTEXITCODE -ne 2) { throw "$smoke must reject missing authorization" }
        Write-Host "PASS $smoke opt-in guard (expected exit 2, no request)"
    }
    cargo test --release --locked --offline -p aries-audit-model --lib
    if ($LASTEXITCODE -ne 0) { throw 'Adapter release tests failed' }
    cargo test --release --locked --offline -p aries-audit-cli --test model_cli
    if ($LASTEXITCODE -ne 0) { throw 'CLI release tests failed' }
    Write-Host 'PASS stage03: synthetic loopback HTTP/SSE only; live inference NOT tested.'
} finally {
    Pop-Location
}
exit 0
