# Windows PowerShell 5.1. Potentially billable. No parameters other than the
# literal opt-in (PowerShell's usual abbreviated switch names are not enough).
Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'
if ($args.Count -ne 1 -or $args[0] -isnot [string] -or $args[0] -cne '-AllowDeepSeek') {
    [Console]::Error.WriteLine('Not authorized: require -AllowDeepSeek only.')
    exit 2
}
if ($PSVersionTable.PSEdition -ne 'Desktop' -or [Console]::IsInputRedirected) {
    [Console]::Error.WriteLine('Use an interactive Windows PowerShell 5.1 console.')
    exit 2
}

$endpoint = 'https://api.deepseek.com/chat/completions'
$root = $null
$configFile = $null
$child = [Diagnostics.Process]::new()
$started = $false
$code = 2
$summary = 'FAIL'
$usage = 'unknown'
try {
    $start = $child.StartInfo
    $start.FileName = [IO.Path]::GetFullPath("$PSScriptRoot\..\target\release\aries-audit.exe")
    if (![IO.File]::Exists($start.FileName)) { throw 'Build release first' }
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = [Text.Encoding]::UTF8

    # On .NET Framework even EnvironmentVariables.Clear() would first copy
    # the entire parent environment. Seed its lazy dictionary empty instead;
    # fail before prompting if this runtime does not support that layout.
    $field = [Diagnostics.ProcessStartInfo].GetField('environmentVariables', 'NonPublic,Instance')
    $vars = [Collections.Specialized.StringDictionary]::new()
    $field.SetValue($start, $vars)
    if (![object]::ReferenceEquals($vars, $start.EnvironmentVariables)) { throw 'Unsupported runtime' }
    $vars['SystemRoot'] = $env:SystemRoot
    $vars['ARIES_AUDIT_COMPAT_ENDPOINT'] = $endpoint

    $temp = [IO.Path]::GetTempPath()
    if ($temp -notmatch '^[a-z]:\\') { throw 'Local temp directory required' }
    $dir = Join-Path $temp ('aries-deepseek-' + [Guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory -Path $dir
    $root = $dir
    $sample = Join-Path $root 'sample'
    $null = New-Item -ItemType Directory -Path $sample
    [IO.File]::WriteAllText((Join-Path $sample 'sample.rs'), "fn sample() {}`n")
    $config = Join-Path $root 'config.json'
    $settings = @{
        provider = 'openai-chat'; model = 'deepseek-flash'; endpoint = $endpoint
        key_env = 'ARIES_AUDIT_COMPAT_KEY'; timeout_ms = 30000; max_output_tokens = 512
    }
    # Keep the model and token ceiling read-only while waiting for input.
    $configFile = [IO.File]::Open($config, 'CreateNew', 'Write', 'Read')
    $bytes = [Text.Encoding]::UTF8.GetBytes(($settings | ConvertTo-Json -Compress))
    $configFile.Write($bytes, 0, $bytes.Length)
    $configFile.Flush()
    $start.Arguments = 'agent model "{0}" --config "{1}" --allow-network --max-steps 2 --format json' -f $sample, $config

    $secret = Read-Host 'New DeepSeek key (billable: deepseek-flash, up to 2 requests, 512 output tokens each)' -AsSecureString
    $ptr = [IntPtr]::Zero
    try {
        if (!$secret.Length -or $secret.Length -gt 4096) { throw 'Invalid input' }
        $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secret)
        $vars['ARIES_AUDIT_COMPAT_KEY'] = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr)
        if ($vars['ARIES_AUDIT_COMPAT_KEY'] -match '[^!-~]') { throw 'Invalid input' }
        $started = $child.Start()
    } finally {
        $vars.Clear()
        if ($ptr -ne [IntPtr]::Zero) { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr) }
        $secret.Dispose()
    }
    if (!$started) { throw 'Start failed' }
    $code = 5
    $stderr = $child.StandardError.ReadToEndAsync()
    $stdout = $child.StandardOutput.ReadToEnd()
    $child.WaitForExit()
    $null = $stderr.GetAwaiter().GetResult()
    if ($child.ExitCode -in 1..7) { $code = $child.ExitCode }
    $result = $stdout | ConvertFrom-Json
    $counts = [ordered]@{}
    foreach ($name in 'input_tokens', 'output_tokens', 'total_tokens') {
        $n = $result.usage.$name
        if ($null -ne $n -and (($n -isnot [int] -and $n -isnot [long]) -or $n -lt 0)) { throw 'Invalid usage' }
        $counts[$name] = $n
    }
    $usage = $counts | ConvertTo-Json -Compress
    $events = $result.events
    if ($child.ExitCode -ne 0 -or $result.exit_code -ne 0 -or $result.command -cne 'agent model' -or
        $result.simulation.simulated -ne $false -or $result.simulation.model -cne 'openai-chat' -or
        $result.simulation.model_source -cne 'http' -or $result.requests -ne 2 -or $result.steps -ne 2 -or
        $result.end_reason -cne 'concluded' -or !$result.complete -or $result.conclusion.claim -cne 'clean' -or
        ($events.kind -join ',') -cne 'session-started,decision,transition,decision,transition,session-finished' -or
        $events[2].step -ne 1 -or $events[2].from -cne 'started' -or $events[2].to -cne 'check-completed' -or
        $events[4].step -ne 2 -or $events[4].from -cne 'check-completed' -or $events[4].to -cne 'concluded' -or
        !$result.audit.complete -or $result.audit.outcome -cne 'clean' -or $result.audit.stats.files_checked -ne 1 -or
        $result.audit.stats.files_skipped -ne 0 -or $result.audit.stats.errors -ne 0 -or $result.audit.stats.findings -ne 0 -or
        $counts.Values -contains $null -or $counts.input_tokens -le 0 -or $counts.output_tokens -le 0 -or
        $counts.output_tokens -gt 1024 -or $counts.total_tokens -ne ($counts.input_tokens + $counts.output_tokens)) {
        throw 'Incomplete smoke evidence'
    }
    $summary = 'PASS requests=2 steps=2 checked=1 findings=0 claim=clean'
    $code = 0
} catch {
    # Never forward raw reports, stderr, exception messages or prompt input.
    $summary = 'FAIL'
} finally {
    try {
        if ($started -and !$child.HasExited) { $child.Kill(); $child.WaitForExit() }
    } catch {
        $code = 5
        $summary = 'FAIL child-stop'
    } finally {
        $child.Dispose()
        if ($configFile) { $configFile.Dispose() }
        if ($root) {
            try { Remove-Item -LiteralPath $root -Recurse -Force }
            catch { $code = 5; $summary = 'FAIL cleanup' }
        }
    }
}
Write-Output "DeepSeek deepseek-flash: $summary exit=$code usage=$usage"
exit $code
