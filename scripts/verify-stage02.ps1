# Offline release acceptance, Windows PowerShell 5.1. No build or real model.
# powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify-stage02.ps1
param([string]$Exe = (Join-Path $PSScriptRoot '..\target\release\aries-audit.exe'))

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$exePath = (Resolve-Path -LiteralPath $Exe).Path
$utf8 = New-Object System.Text.UTF8Encoding($false)
$script:cases = 0
$script:failures = 0

function Test-Case($Name, [scriptblock]$Body) {
    $script:cases++
    try {
        & $Body
        Write-Host "PASS  $Name"
    } catch {
        $script:failures++
        Write-Host "FAIL  $Name (line $($_.InvocationInfo.ScriptLineNumber)): $_"
    }
}

function Invoke-Exe([string[]]$Arguments, [int]$Code, [string]$Diagnostic) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $exePath
    # All arguments are fixed tokens or file/directory names without trailing separators.
    $psi.Arguments = '"' + ($Arguments -join '" "') + '"'
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.StandardErrorEncoding = $utf8
    $p = [System.Diagnostics.Process]::Start($psi)
    try {
        $output = $p.StandardOutput.ReadToEndAsync()
        $errors = $p.StandardError.ReadToEndAsync()
        if (!$p.WaitForExit(30000)) { $p.Kill(); $p.WaitForExit(); throw 'EXE timed out' }
        $stdout = $output.Result
        $stderr = $errors.Result
        if ($p.ExitCode -ne $Code) { throw "exit=$($p.ExitCode), expected $Code; stderr: $stderr" }
        if ($Code -eq 2) {
            if ($stdout.Length -or !$stderr.Contains($Diagnostic)) {
                throw "expected empty stdout and '$Diagnostic' on stderr; got stdout=$stdout stderr=$stderr"
            }
            return
        }
        if ($stderr.Length) { throw "unexpected stderr: $stderr" }
        return $stdout
    } finally { $p.Dispose() }
}

# Compare parsed values, including JSON types, nested arrays and explicit nulls.
function Assert-Json($Actual, $Expected, $Label) {
    $a = ConvertTo-Json -InputObject $Actual -Compress -Depth 20
    $b = ConvertTo-Json -InputObject $Expected -Compress -Depth 20
    if ($a -cne $b) { throw "$Label expected $b, got $a" }
}

function Assert-Event($Seq, $Step, $Kind, $From, $To, $Pattern = '\S') {
    $e = $doc.events[$Seq - 1]
    Assert-Json @($e.seq, $e.step, $e.kind, $e.from, $e.to) @($Seq, $Step, $Kind, $From, $To) "event $Seq"
    if ($e.detail -cnotmatch $Pattern) { throw "event $Seq expected /$Pattern/, got $($e.detail)" }
}

# Steps counts consumed decisions. CheckAt is the step executing the audit, or 0 for no audit.
function Assert-Session {
    param($Target, [int]$Steps = 3, [int]$CheckAt = 2, $Reason = 'concluded',
          [string]$Provider, [string[]]$Lines = @(), [int]$Budget = 8, [int]$CancelAfter,
          [string]$Detail = '\S', [switch]$Repeat)
    $code = switch ($Reason) {
        'concluded' { $Target.Code }
        'step-budget-exhausted' { 4 }
        'model-error' { 5 }
        'cancelled' { 6 }
        default { 7 }
    }
    $scan = @($Target.Path, '--format', 'json') + $Target.Options
    $cmd = @('agent', 'demo') + $scan
    if ($Provider) { $cmd += @('--provider', $Provider) } else { $Provider = 'scripted-mock' }
    if ($Budget -ne 8) { $cmd += @('--max-steps', $Budget) }
    if ($CancelAfter) { $cmd += @('--cancel-after', $CancelAfter) }
    $source = 'built-in'
    $entries = 3
    if ($Provider -eq 'observing-mock') { $entries = 0 }
    if ($Lines.Count) {
        [IO.File]::WriteAllLines($scriptFile, $Lines, $utf8)
        $cmd += @('--script', $scriptFile)
        $source = 'file'
        $entries = $Lines.Count
    }
    $raw = Invoke-Exe $cmd $code
    if ($Repeat -and !$raw.Equals((Invoke-Exe $cmd $code))) { throw 'stdout differs across runs' }
    $doc = ConvertFrom-Json -InputObject $raw
    $sim = $doc.simulation
    Assert-Json @($doc.schema_version, $doc.tool.name, $doc.command) @(1, 'aries-audit', 'agent demo') 'identity'
    Assert-Json @($sim.simulated, $sim.model, $sim.model_source, $sim.script_entries) @($true, $Provider, $source, $entries) 'provider'
    $complete = ($Reason -eq 'concluded' -and $Target.Skips -eq 0)
    Assert-Json @($doc.steps, $doc.max_steps, $doc.end_reason, $doc.exit_code, $doc.complete) @($Steps, $Budget, $Reason, $code, $complete) 'session'
    $root = $Target.Path.Replace('\', '/').Replace('//?/', '')
    if ($doc.target.root -ine $root) { throw "wrong target: $($doc.target.root)" }
    if ($Reason -eq 'concluded') {
        Assert-Json $doc.conclusion.claim $Target.Claim 'claim'
        if (!$doc.conclusion.summary) { throw 'missing summary' }
    } elseif ($null -ne $doc.conclusion) { throw 'unexpected conclusion' }
    if ($CheckAt) {
        $review = Invoke-Exe (@('review') + $scan) $Target.Code | ConvertFrom-Json
        Assert-Json $doc.audit $review 'audit vs review'
        Assert-Json $doc.target $review.target 'target'
        Assert-Json $doc.tool $review.tool 'tool'
        $stats = $doc.audit.stats
        Assert-Json @($doc.audit.outcome, $doc.audit.complete, $stats.files_checked, $stats.findings, $stats.files_skipped, $stats.errors) `
            @($Target.Claim, ($Target.Skips -eq 0), $Target.Checked, $Target.Findings, $Target.Skips, 0) 'audit facts'
        if ($Target.Skips) { Assert-Json $doc.audit.skipped[0].reason $Target.SkipReason 'skip reason' }
    } elseif ($null -ne $doc.audit) { throw 'audit present before authorized check' }

    # Each decision has exactly one transition or rejection. Stops between decisions consume no step.
    $phase = 'started'
    Assert-Event 1 0 'session-started' $null $phase "model=$Provider "
    for ($i = 1; $i -le $Steps; $i++) {
        $kind = 'transition'
        $next = $phase
        $decision = '^note:'
        $effect = '\S'
        if ($i -eq $CheckAt) {
            $next = 'check-completed'
            $decision = '^request-quality-check$'
            $effect = "outcome=$($Target.Claim) "
        } elseif ($i -eq $Steps -and $code -eq 7) {
            $next = $Reason
            $kind = 'rejection'
            $decision = '\S'
            $effect = $Detail
        } elseif ($i -eq $Steps -and $Reason -eq 'concluded') {
            $next = $Reason
            $decision = if ($Provider -eq 'observing-mock') { "^conclude $($Target.Claim)" } else { '^conclude observed' }
        }
        Assert-Event (2 * $i) $i 'decision' $phase $null $decision
        Assert-Event (2 * $i + 1) $i $kind $phase $next $effect
        $phase = $next
    }
    $last = 2 * $Steps + 2
    if ($code -in 4, 5, 6) {
        Assert-Event $last $Steps $Reason $phase $Reason $Detail
        $last++
    }
    Assert-Event $last $Steps 'session-finished' $Reason $null "end_reason=$Reason "
    Assert-Json $doc.events.Count $last 'event count'
}

function Test-Usage($Name, $Path, $Diagnostic, [string[]]$Options = @()) {
    Test-Case $Name { Invoke-Exe (@('agent', 'demo', $Path, '--format', 'json') + $Options) 2 $Diagnostic }
}

function Get-Snapshot($Path) {
    Get-ChildItem -LiteralPath $Path -Force -Recurse | Sort-Object FullName | ForEach-Object {
        $_.FullName
        if (!$_.PSIsContainer) { (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash }
    }
}

Write-Host "exe: $exePath"
$work = Join-Path $repo ('target\verify-stage02-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $scriptFile = Join-Path $work 'mock script.txt'
    $mixedDir = Join-Path $work 'mixed scan'
    New-Item -ItemType Directory -Path $mixedDir | Out-Null
    [IO.File]::WriteAllText((Join-Path $mixedDir 'bad.rs'), "fn main() {}  `n", $utf8)
    [IO.File]::WriteAllBytes((Join-Path $mixedDir 'blob.rs'), [byte[]](0xff, 0xfe))
    $clean = @{ Path=(Join-Path $repo 'fixtures\clean'); Options=@(); Code=0; Claim='clean'; Checked=3; Findings=0; Skips=0 }
    $issues = @{ Path=(Join-Path $repo 'fixtures\issues'); Options=@(); Code=1; Claim='issues-found'; Checked=3; Findings=3; Skips=0 }
    $limited = @{ Path=$clean.Path; Options=@('--max-file-size', '8'); Code=3; Claim='incomplete'; Checked=0; Findings=0; Skips=3; SkipReason='too-large' }
    $mixed = @{ Path=$mixedDir; Options=@(); Code=1; Claim='issues-found'; Checked=1; Findings=1; Skips=1; SkipReason='invalid-utf8' }
    $trees = @($clean.Path, $issues.Path, $mixedDir)
    $before = Get-Snapshot $trees
    $check = 'request-quality-check'
    $observe = 'observing-mock'
    Test-Case 'default clean' { Assert-Session $clean }
    Test-Case 'default findings stable' { Assert-Session $issues -Repeat }
    Test-Case 'explicit scripted' { Assert-Session $issues -Provider scripted-mock }
    Test-Case 'script file' { Assert-Session $clean 2 1 -Provider scripted-mock -Lines @($check, 'conclude observed') }
    Test-Case 'incomplete' { Assert-Session $limited }
    Test-Case 'findings and skipped' { Assert-Session $mixed }
    Test-Case 'observe clean' { Assert-Session $clean 2 1 -Provider $observe }
    Test-Case 'observe findings stable' { Assert-Session $issues 2 1 -Provider $observe -Repeat }
    Test-Case 'observe incomplete' { Assert-Session $limited 2 1 -Provider $observe }
    Test-Case 'observe findings and skipped' { Assert-Session $mixed 2 1 -Provider $observe }

    Test-Case 'unregistered tool' { Assert-Session $clean 1 0 action-rejected -Lines 'dummy-tool' -Detail 'dummy-tool.*not authorized' }
    Test-Case 'redirect' { Assert-Session $clean 1 0 action-rejected -Lines "$check path=$mixedDir" -Detail 'redirect rejected' }
    Test-Case 'early clean' { Assert-Session $clean 1 0 illegal-transition -Lines 'conclude clean' -Detail 'conclude' }
    Test-Case 'double check' { Assert-Session $issues 2 1 illegal-transition -Lines @($check, $check) -Detail 'at most once' }
    Test-Case 'false clean on findings' { Assert-Session $issues 2 1 conclusion-rejected -Lines @($check, 'conclude clean') -Detail 'clean.*issues-found' }
    Test-Case 'false clean on skips' { Assert-Session $limited 2 1 conclusion-rejected -Lines @($check, 'conclude clean') -Detail 'clean.*incomplete' }
    Test-Case 'model error before' { Assert-Session $clean 0 0 model-error -Lines 'error offline' -Detail 'simulated-failure.*offline' }
    Test-Case 'model error after' { Assert-Session $issues 1 1 model-error -Lines @($check, 'error offline') -Detail 'simulated-failure' }
    Test-Case 'script exhausted' { Assert-Session $clean 1 1 model-error -Lines $check -Detail 'script-exhausted' }
    Test-Case 'budget before' { Assert-Session $clean 1 0 step-budget-exhausted -Budget 1 }
    Test-Case 'budget after' { Assert-Session $issues 2 2 step-budget-exhausted -Budget 2 }
    Test-Case 'cancel before' { Assert-Session $clean 1 0 cancelled -CancelAfter 1 }
    Test-Case 'cancel after' { Assert-Session $issues 2 2 cancelled -CancelAfter 2 }
    Test-Case 'cancel wins over budget' { Assert-Session $clean 1 1 cancelled -Provider $observe -CancelAfter 1 -Budget 1 }

    Test-Usage 'missing target' (Join-Path $work 'missing') 'path-not-found'
    Test-Usage 'file target' (Join-Path $mixedDir 'bad.rs') 'not-a-directory'
    Test-Usage 'missing script' $clean.Path 'cannot read script' @('--script', (Join-Path $work 'missing.txt'))
    Test-Usage 'invalid budget' $clean.Path '--max-steps' @('--max-steps', '0')
    Test-Usage 'unknown provider' $clean.Path 'unknown provider' @('--provider', 'unknown-mock')
    Test-Usage 'duplicate provider' $clean.Path '--provider' @('--provider', $observe, '--provider', 'scripted-mock')
    Test-Usage 'provider conflict' $clean.Path '--script' @('--provider', $observe, '--script', $scriptFile)
    Test-Usage 'script conflict' $clean.Path '--script' @('--script', $scriptFile, '--provider', $observe)
    Test-Case 'targets unchanged' { Assert-Json (Get-Snapshot $trees) $before 'listing and SHA256' }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
Write-Host "cases=$script:cases failures=$script:failures"
if ($script:failures) { exit 1 }
exit 0
