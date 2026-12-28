# Opt-in, potentially billable. This is NOT called with authorization by any test.
# ARIES_OPENAI_API_KEY is consumed only by the pinned provider in the child.
[CmdletBinding()]
param([switch]$AllowOpenAI, [string]$Model, [int]$MaxOutputTokens)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'
if (!$AllowOpenAI -or $Model -cnotmatch '^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$' -or
    $Model -match '^sk-|\.\.' -or $MaxOutputTokens -lt 16 -or $MaxOutputTokens -gt 4096) {
    [Console]::Error.WriteLine('Not authorized or invalid options: require -AllowOpenAI -Model <approved-id> -MaxOutputTokens <16..4096>.')
    exit 2
}

$exe = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\target\release\aries-audit.exe')).Path
$root = Join-Path ([IO.Path]::GetTempPath()) ('aries-smoke-' + [Guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $root
try {
    $sample = Join-Path $root 'sample'
    $null = New-Item -ItemType Directory -Path $sample
    [IO.File]::WriteAllText((Join-Path $sample 'sample.rs'), "fn sample() {}`n")
    $path = Join-Path $root 'config.json'
    $settings = @{
        provider = 'openai-responses'; endpoint = 'https://api.openai.com/v1/responses'
        key_env = 'ARIES_OPENAI_API_KEY'; model = $Model
        timeout_ms = 30000; max_output_tokens = $MaxOutputTokens
    }
    [IO.File]::WriteAllText($path, ($settings | ConvertTo-Json -Compress))
    # One invocation, fixed synthetic target, two attempts at most. No retries.
    $lines = & $exe agent model $sample --config $path --allow-network --max-steps 2 --format json
    $code = $LASTEXITCODE
    if ($code -eq 2) { exit 2 }
    $result = ($lines -join "`n") | ConvertFrom-Json
    Write-Host "OpenAI smoke: requests=$($result.requests) max_output_tokens=$MaxOutputTokens exit=$code end=$($result.end_reason)"
    Write-Host ('usage=' + ($result.usage | ConvertTo-Json -Compress))
    if ($code -ne 0) {
        foreach ($event in $result.events) {
            if ($event.kind -ceq 'model-error') { [Console]::Error.WriteLine($event.detail) }
        }
        exit $code
    }
    if ($result.command -cne 'agent model' -or $result.simulation.simulated -or
        $result.simulation.model -cne 'openai-responses' -or $result.requests -ne 2 -or
        $result.steps -ne 2 -or $result.end_reason -cne 'concluded' -or !$result.complete -or
        $result.audit.stats.files_checked -ne 1 -or $result.audit.stats.findings -ne 0 -or
        $result.conclusion.claim -cne 'clean') { throw 'Unexpected smoke evidence' }
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
exit 0
