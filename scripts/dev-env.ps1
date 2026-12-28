# Activates a Rust toolchain for the current PowerShell session only.
#
# Usage (from the repository root):
#   . .\scripts\dev-env.ps1
#   cargo test --workspace
#
# Nothing is installed, no system setting or persistent environment variable is
# modified: every change below is scoped to the calling process.
#
# Resolution order:
#   1. `cargo` already on PATH -> nothing to do.
#   2. ARIES_TOOLCHAIN (or the default portable toolchain root) -> reuse it.

# Note: $ErrorActionPreference is deliberately left untouched so that cargo's
# normal progress output on stderr is not turned into terminating errors.
if (Get-Command cargo -ErrorAction SilentlyContinue) {
    Write-Host "cargo already available: $((Get-Command cargo).Source)"
    return
}

$root = if ($env:ARIES_TOOLCHAIN) { $env:ARIES_TOOLCHAIN } else { 'D:\program\dev-tools\aries' }
$cargo = Join-Path $root 'cargo\bin\cargo.exe'
if (-not (Test-Path $cargo)) {
    throw "No Rust toolchain found. Install rustup (https://rustup.rs) or set ARIES_TOOLCHAIN to a portable toolchain root."
}

$env:CARGO_HOME = Join-Path $root 'cargo'
$env:RUSTUP_HOME = Join-Path $root 'rustup'
$env:Path = "$env:CARGO_HOME\bin;$env:Path"

# MSVC linker + Windows SDK, only when a portable copy exists next to cargo.
$vc = Join-Path $root 'msvc\VC\Tools\MSVC\14.44.35207'
$sdk = Join-Path $root 'sdk\c'
$sdkVersion = '10.0.26100.0'
if (Test-Path (Join-Path $vc 'bin\Hostx64\x64\cl.exe')) {
    $env:Path = "$vc\bin\Hostx64\x64;$sdk\bin\$sdkVersion\x64;$env:Path"
    $env:INCLUDE = "$vc\include;$sdk\Include\$sdkVersion\ucrt;$sdk\Include\$sdkVersion\um;$sdk\Include\$sdkVersion\shared;$sdk\Include\$sdkVersion\winrt"
    $env:LIB = "$vc\lib\x64;$sdk\ucrt\x64;$sdk\um\x64"
    $env:VCToolsInstallDir = "$vc\"
    $env:WindowsSdkDir = "$sdk\"
    $env:WindowsSDKVersion = "$sdkVersion\"
}

Write-Host "cargo: $((Get-Command cargo).Source)"
Write-Host "CARGO_HOME=$env:CARGO_HOME"
Write-Host "RUSTUP_HOME=$env:RUSTUP_HOME"
