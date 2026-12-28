# Reproducible acceptance run for Aries Audit stage 1.
#
# Usage (from the repository root):
#   . .\scripts\dev-env.ps1
#   cargo build --workspace --release
#   powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\verify.ps1
#
# The script only creates fixtures inside the system temp directory, runs the
# built aries-audit.exe against them, and reports PASS/FAIL per case. It exits
# with code 1 if any expectation fails. Nothing outside the temp directory is
# written, and no network access or external command execution happens.

param(
    [string]$Exe = (Join-Path $PSScriptRoot '..\target\release\aries-audit.exe')
)

$ErrorActionPreference = 'Stop'
$utf8 = New-Object System.Text.UTF8Encoding($false)

function Quote-Arg([string]$value) {
    if ($value -match '[\s"]') { return '"' + ($value -replace '"', '\"') + '"' }
    return $value
}

function Invoke-Exe {
    param([string[]]$Arguments)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $script:ExePath
    $psi.Arguments = ($Arguments | ForEach-Object { Quote-Arg $_ }) -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [System.Text.Encoding]::UTF8
    $process = [System.Diagnostics.Process]::Start($psi)
    $stdout = $process.StandardOutput.ReadToEnd()
    $stderr = $process.StandardError.ReadToEnd()
    $process.WaitForExit()
    return [pscustomobject]@{
        ExitCode = $process.ExitCode
        StdOut   = $stdout
        StdErr   = $stderr
    }
}

$script:failures = 0
$script:cases = 0

function Test-Case {
    param(
        [string]$Name,
        [string[]]$Arguments,
        [int]$ExpectExit,
        [string[]]$ExpectStdOut = @(),
        [string[]]$ExpectStdErr = @(),
        [string]$ExpectEmptyStdOut = 'no'
    )
    $script:cases++
    $result = Invoke-Exe -Arguments $Arguments
    $problems = New-Object System.Collections.Generic.List[string]
    if ($result.ExitCode -ne $ExpectExit) {
        $problems.Add("exit code $($result.ExitCode) != expected $ExpectExit")
    }
    # `.Contains` is an ordinal (case sensitive, no wildcard) comparison, so
    # needles such as `"findings": []` are matched literally.
    foreach ($needle in $ExpectStdOut) {
        if (-not $result.StdOut.Contains($needle)) { $problems.Add("stdout missing: $needle") }
    }
    foreach ($needle in $ExpectStdErr) {
        if (-not $result.StdErr.Contains($needle)) { $problems.Add("stderr missing: $needle") }
    }
    if ($ExpectEmptyStdOut -eq 'yes' -and $result.StdOut.Trim().Length -ne 0) {
        $problems.Add("stdout should be empty but was $($result.StdOut.Length) chars")
    }
    if ($problems.Count -eq 0) {
        Write-Host ("PASS  {0,-34} exit={1}" -f $Name, $result.ExitCode)
    }
    else {
        $script:failures++
        Write-Host ("FAIL  {0,-34} exit={1} -> {2}" -f $Name, $result.ExitCode, ($problems -join '; '))
        Write-Host "----- stdout -----"
        Write-Host $result.StdOut
        Write-Host "----- stderr -----"
        Write-Host $result.StdErr
    }
    return $result
}

$script:ExePath = (Resolve-Path -LiteralPath $Exe).Path
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Write-Host "exe: $script:ExePath"
Write-Host "repo: $repo"
Write-Host ''

$work = Join-Path ([System.IO.Path]::GetTempPath()) ("aries-audit-verify-" + [System.Guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Path $work -Force | Out-Null

function New-FixtureDir([string]$relative) {
    $path = Join-Path $work $relative
    New-Item -ItemType Directory -Path $path -Force | Out-Null
    return $path
}

function Write-Fixture([string]$relative, [string]$text) {
    $path = Join-Path $work $relative
    $dir = Split-Path $path -Parent
    if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
    [System.IO.File]::WriteAllText($path, $text, $utf8)
    return $path
}

try {
    # --- 1. self documentation -------------------------------------------
    Test-Case -Name 'help' -Arguments @('--help') -ExpectExit 0 `
        -ExpectStdOut @('aries-audit review <path>', 'EXIT CODES:', 'QA001', 'node_modules') | Out-Null

    Test-Case -Name 'version' -Arguments @('--version') -ExpectExit 0 `
        -ExpectStdOut @('aries-audit 0.1.0') | Out-Null

    Test-Case -Name 'no-arguments' -Arguments @() -ExpectExit 2 -ExpectEmptyStdOut 'yes' `
        -ExpectStdErr @('error: missing command') | Out-Null

    # --- 2. positive / negative reviews of the checked in fixtures -------
    $issues = Join-Path $repo 'fixtures\issues'
    $clean = Join-Path $repo 'fixtures\clean'
    $ignored = Join-Path $repo 'fixtures\ignored-dirs'

    $issuesJson = Test-Case -Name 'issues-json' -Arguments @('review', $issues, '--format', 'json') -ExpectExit 1 `
        -ExpectStdOut @('"outcome": "issues-found"', '"findings": 3', '"rule_id": "QA001"', '"rule_id": "QA002"', '"file": "java/Bad.java"')

    Test-Case -Name 'issues-text-default' -Arguments @('review', $issues) -ExpectExit 1 `
        -ExpectStdOut @('findings (3):', 'src/lib.rs:3:10  QA001 low', 'outcome: issues-found (complete=true)') | Out-Null

    Test-Case -Name 'clean-json' -Arguments @('review', $clean, '--format', 'json') -ExpectExit 0 `
        -ExpectStdOut @('"outcome": "clean"', '"complete": true', '"findings": []') | Out-Null

    Test-Case -Name 'ignored-dirs-json' -Arguments @('review', $ignored, '--format', 'json') -ExpectExit 0 `
        -ExpectStdOut @('"outcome": "clean"', '"files_discovered": 1') | Out-Null

    # --- 3. invalid input -------------------------------------------------
    Test-Case -Name 'missing-path' -Arguments @('review', (Join-Path $work 'no-such-dir'), '--format', 'json') -ExpectExit 2 -ExpectEmptyStdOut 'yes' `
        -ExpectStdErr @('path-not-found') | Out-Null

    Test-Case -Name 'file-instead-of-dir' -Arguments @('review', (Join-Path $clean 'src\main.rs')) -ExpectExit 2 -ExpectEmptyStdOut 'yes' `
        -ExpectStdErr @('not-a-directory') | Out-Null

    Test-Case -Name 'unknown-option' -Arguments @('review', $clean, '--nope') -ExpectExit 2 -ExpectEmptyStdOut 'yes' `
        -ExpectStdErr @('unknown option: --nope') | Out-Null

    Test-Case -Name 'unsupported-format' -Arguments @('review', $clean, '--format', 'xml') -ExpectExit 2 -ExpectEmptyStdOut 'yes' `
        -ExpectStdErr @('unsupported format: xml') | Out-Null

    Test-Case -Name 'missing-target' -Arguments @('review', '--format', 'json') -ExpectExit 2 -ExpectEmptyStdOut 'yes' `
        -ExpectStdErr @('requires a target directory') | Out-Null

    # --- 4. stable JSON ---------------------------------------------------
    $second = Test-Case -Name 'issues-json-repeat' -Arguments @('review', $issues, '--format', 'json') -ExpectExit 1
    $script:cases++
    if ($issuesJson.StdOut -ceq $second.StdOut) {
        Write-Host ("PASS  {0,-34} identical stdout over two runs" -f 'json-determinism')
    }
    else {
        $script:failures++
        Write-Host ("FAIL  {0,-34} stdout differs between runs" -f 'json-determinism')
    }

    # --- 5. incomplete scan ----------------------------------------------
    $incomplete = New-FixtureDir 'incomplete'
    Write-Fixture 'incomplete\ok.rs' "fn main() {}`n" | Out-Null
    Write-Fixture 'incomplete\notes.txt' "not source`n" | Out-Null
    [System.IO.File]::WriteAllBytes((Join-Path $incomplete 'blob.rs'), [byte[]](0xff, 0xfe, 0x00))

    Test-Case -Name 'incomplete-scan' -Arguments @('review', $incomplete, '--format', 'json') -ExpectExit 3 `
        -ExpectStdOut @('"outcome": "incomplete"', '"complete": false', '"reason": "invalid-utf8"', '"files_not_source": 1') | Out-Null

    Test-Case -Name 'max-file-size' -Arguments @('review', $clean, '--format', 'json', '--max-file-size', '8') -ExpectExit 3 `
        -ExpectStdOut @('"reason": "too-large"', '"files_checked": 0', '"files_skipped": 3') | Out-Null

    # --- 6. chinese + space path -----------------------------------------
    $cn = New-FixtureDir '审计 样例 空格'
    Write-Fixture '审计 样例 空格\缺陷 文件.rs' "fn main() {   `n}`n" | Out-Null

    Test-Case -Name 'chinese-space-path' -Arguments @('review', $cn, '--format', 'json') -ExpectExit 1 `
        -ExpectStdOut @('"file": "缺陷 文件.rs"', '审计 样例 空格', '"findings": 1') | Out-Null

    # --- 7. ignored directories + junction -------------------------------
    $outside = New-FixtureDir 'outside-target'
    Write-Fixture 'outside-target\leak.ts' "export const leaked = 1;   `n" | Out-Null
    $policy = New-FixtureDir 'policy'
    Write-Fixture 'policy\src\real.rs' "fn main() {}`n" | Out-Null
    Write-Fixture 'policy\.git\hooks\pre-commit.rs' "let bad = 1;   `n" | Out-Null
    Write-Fixture 'policy\node_modules\pkg\index.ts' "export const a = 1;   `n" | Out-Null
    Write-Fixture 'policy\target\debug\gen.rs' "pub fn g() {}   `n" | Out-Null
    Write-Fixture 'policy\README.md' "# not a source file`n" | Out-Null
    $link = Join-Path $policy 'linked'
    $junctions = (& cmd /c mklink /J "`"$link`"" "`"$outside`"" 2>&1 | Out-String).Trim()
    $junctionOk = Test-Path -LiteralPath $link
    Write-Host "info  junction created: $junctionOk ($junctions)"

    Test-Case -Name 'ignored-dirs-and-junction' -Arguments @('review', $policy, '--format', 'json') -ExpectExit 0 `
        -ExpectStdOut @('"outcome": "clean"', '"files_discovered": 1', '"files_checked": 1') | Out-Null

    $policyResult = Invoke-Exe -Arguments @('review', $policy, '--format', 'json')
    $script:cases++
    if ($policyResult.StdOut -notlike '*leak*' -and $policyResult.StdOut -notlike '*pre-commit*' -and
        $policyResult.StdOut -notlike '*pkg/index.ts*' -and $policyResult.StdOut -notlike '*debug/gen.rs*') {
        Write-Host ("PASS  {0,-34} ignored dirs and junction target never reported" -f 'ignored-scope-proof')
    }
    else {
        $script:failures++
        Write-Host ("FAIL  {0,-34} out of scope content was reported" -f 'ignored-scope-proof')
        Write-Host $policyResult.StdOut
    }
    if ($junctionOk) {
        $script:cases++
        if ($policyResult.StdOut -like '*"path": "linked"*' -and $policyResult.StdOut -like '*"reason": "link"*') {
            Write-Host ("PASS  {0,-34} junction recorded as skipped link" -f 'junction-skipped')
        }
        else {
            $script:failures++
            Write-Host ("FAIL  {0,-34} junction not recorded in skipped" -f 'junction-skipped')
            Write-Host $policyResult.StdOut
        }
    }

    # --- 8. read-only target ---------------------------------------------
    $ro = New-FixtureDir 'readonly'
    $roFile = Write-Fixture 'readonly\frozen.rs' "fn main() {   `n}`n"
    $roPerms = [System.IO.File]::GetAttributes($roFile)
    [System.IO.File]::SetAttributes($roFile, [System.IO.FileAttributes]::ReadOnly)
    $beforeHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $roFile).Hash
    $beforeList = (Get-ChildItem -LiteralPath $ro -Recurse -Force | ForEach-Object { $_.FullName } | Sort-Object) -join '|'

    Test-Case -Name 'read-only-target' -Arguments @('review', $ro, '--format', 'json') -ExpectExit 1 `
        -ExpectStdOut @('"file": "frozen.rs"', '"rule_id": "QA001"') | Out-Null

    $afterHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $roFile).Hash
    $afterList = (Get-ChildItem -LiteralPath $ro -Recurse -Force | ForEach-Object { $_.FullName } | Sort-Object) -join '|'
    $script:cases++
    if ($beforeHash -eq $afterHash -and $beforeList -eq $afterList) {
        Write-Host ("PASS  {0,-34} content and listing unchanged" -f 'read-only-untouched')
    }
    else {
        $script:failures++
        Write-Host ("FAIL  {0,-34} target was modified" -f 'read-only-untouched')
    }
    [System.IO.File]::SetAttributes($roFile, [System.IO.FileAttributes]::Normal)
}
finally {
    # Junctions are removed before the tree so cleanup cannot follow them.
    if ($link -and (Test-Path -LiteralPath $link)) { & cmd /c rmdir "`"$link`"" | Out-Null }
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host ''
Write-Host ("cases={0} failures={1}" -f $script:cases, $script:failures)
if ($script:failures -gt 0) { exit 1 }
exit 0
