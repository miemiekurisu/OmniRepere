param(
    [ValidateRange(1000, 100000)][int]$Count = 5000,
    [ValidateRange(5, 50)][int]$Rounds = 20,
    [ValidatePattern('^[a-zA-Z0-9_-]{1,48}$')][string]$Tag = 'run',
    [switch]$SkipGui,
    [switch]$Diagnostics,
    [ValidateRange(0, 120)][int]$IdleSeconds = 5
)
$ErrorActionPreference = 'Stop'
# One run directory holds every stage's evidence, so a failure is still readable after the process
# is gone and deleting _tmp removes the whole thing without touching tracked source.
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$run = Join-Path $repo ('_tmp/tests/gui-native/run/' + $Tag + '-' + [guid]::NewGuid().ToString('N'))
$logDir = Join-Path $run 'logs'
$tempDir = Join-Path $run 'temp'
New-Item -ItemType Directory -Force -Path $logDir, $tempDir | Out-Null
$utf8 = [Text.UTF8Encoding]::new($false)
$hostExe = (Get-Process -Id $PID).Path
$siblingNames = @('personal-searchd', 'personal-indexd', 'personal-queryd')
# Snapshotted before preflight: a refusal in preflight must leave every daemon the caller already
# had exactly where it was, so the sweep at the end needs to know what it is allowed to touch.
$preexistingSiblings = [Collections.Generic.HashSet[int]]::new()
foreach ($before in @(Get-Process -Name $siblingNames -ErrorAction SilentlyContinue)) {
    [void]$preexistingSiblings.Add($before.Id)
}
$runJson = Join-Path $run 'run.json'
$report = [ordered]@{
    success = $false
    tag = $Tag
    commit = (& git -C $repo rev-parse HEAD)
    dirty = [bool](@(& git -C $repo status --porcelain --untracked-files=normal).Count)
    rustc = (& rustc --version)
    count = $Count
    rounds = $Rounds
    skip_gui = [bool]$SkipGui
    diagnostics = [bool]$Diagnostics
    run = $run
    started_at = (Get-Date).ToString('o')
    stages = [ordered]@{}
}
function Format-NativeArg([string]$V) {
    # Start-Process receives one argument string, so a value with a space has to be quoted the way
    # CommandLineToArgvW reads it.  A run of backslashes doubles up when it sits in front of a quote
    # or at the very end of the value, and a quote itself takes one escaping backslash.  Doubling
    # only the trailing run, as an earlier revision did, silently dropped a backslash that came
    # directly before a quote inside the value.
    # An empty value matches no whitespace and no quote, so the test below would hand it back bare
    # and it would vanish from the command line -- the child sees one argument fewer.
    if ($V.Length -eq 0) { return '""' }
    if ($V -notmatch '[\s"]') { return $V }
    $quoted = [Text.StringBuilder]::new()
    [void]$quoted.Append('"')
    $backslashes = 0
    foreach ($character in $V.ToCharArray()) {
        if ($character -eq '\') { $backslashes++; continue }
        if ($character -eq '"') {
            [void]$quoted.Append(('\' * ($backslashes * 2 + 1)) + '"')
        }
        else {
            if ($backslashes -gt 0) { [void]$quoted.Append('\' * $backslashes) }
            [void]$quoted.Append($character)
        }
        $backslashes = 0
    }
    if ($backslashes -gt 0) { [void]$quoted.Append('\' * ($backslashes * 2)) }
    [void]$quoted.Append('"')
    return $quoted.ToString()
}
function Read-Text([string]$Path) {
    # A daemon keeps its redirected stdout handle open and its children inherit it, so a read that
    # asks for anything but shared access races the writer.
    if (-not (Test-Path -LiteralPath $Path)) { return '' }
    $stream = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try {
        $reader = [IO.StreamReader]::new($stream, $utf8, $true)
        try { $reader.ReadToEnd() } finally { $reader.Dispose() }
    }
    finally { $stream.Dispose() }
}
function Stop-Quietly([int]$Id) {
    try { Stop-Process -Id $Id -Force -ErrorAction Stop } catch { }
}
function Invoke-Tool {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [string[]]$Arguments = @(),
        [Parameter(Mandatory = $true)][string]$Name,
        [ValidateRange(1, 7200)][int]$TimeoutSeconds = 900
    )
    # Files rather than in-memory pipes on purpose: a launched daemon inherits the write handle, so
    # a drained pipe never reaches EOF and a reader that waits for exit would block forever.
    # One stable name per stage means a retry replaces its own previous attempt; Wait-Until keeps
    # the text of the last failure, so the log directory stays small without losing the reason.
    $stdoutPath = Join-Path $logDir ($Name + '.out.txt')
    $stderrPath = Join-Path $logDir ($Name + '.err.txt')
    $argumentLine = (@($Arguments | ForEach-Object { Format-NativeArg $_ }) -join ' ')
    $process = Start-Process -FilePath $FilePath -ArgumentList $argumentLine -WorkingDirectory $repo `
        -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput $stdoutPath -RedirectStandardError $stderrPath
    # Started children are reaped by Invoke-Tool's own timeout path, so they need no sweep here.
    try {
        if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
            throw "$Name did not finish within $TimeoutSeconds seconds."
        }
        # The timed overload returns as soon as the process is gone; the untimed call additionally
        # waits for the redirected streams to drain, so a fast exit is not read as empty output.
        $null = $process.WaitForExit()
        return [ordered]@{
            exit = $process.ExitCode
            output = Read-Text $stdoutPath
            error = Read-Text $stderrPath
            stdout_path = $stdoutPath
            stderr_path = $stderrPath
        }
    }
    finally {
        if ($process.HasExited) { $process.Dispose() } else { Stop-Quietly $process.Id }
    }
}
function Wait-Until {
    param(
        [Parameter(Mandatory = $true)][string]$What,
        [ValidateRange(1, 3600)][int]$TimeoutSeconds = 60,
        [ValidateRange(250, 60000)][int]$PollMilliseconds = 250,
        [ValidateRange(0, 400)][int]$MaximumAttempts = 0,
        [Parameter(Mandatory = $true)][scriptblock]$Test
    )
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $attempts = 0
    $last = 'not attempted'
    while ($true) {
        $attempts++
        try {
            $value = & $Test
            if ($value) { return $value }
            $last = "$What reported not-ready (attempt $attempts)."
        }
        catch { $last = $_.Exception.Message }
        if ($MaximumAttempts -gt 0 -and $attempts -ge $MaximumAttempts) {
            throw "$What did not succeed after $attempts attempts. Last: $last"
        }
        if ($watch.ElapsedMilliseconds -ge ($TimeoutSeconds * 1000)) {
            throw "$What did not succeed within $TimeoutSeconds seconds. Last: $last"
        }
        Start-Sleep -Milliseconds $PollMilliseconds
    }
}
function Invoke-Stage {
    param([Parameter(Mandatory = $true)][string]$Name, [Parameter(Mandatory = $true)][scriptblock]$Body)
    $watch = [Diagnostics.Stopwatch]::StartNew()
    # Write-Host rather than Write-Output: every call site takes `$null = Invoke-Stage ...` so that
    # the stage detail can be returned, and pipeline output on that path is thrown away -- a run
    # launched in the background would otherwise print nothing until the report appeared.
    Write-Host "[run] $Name"
    try {
        $detail = & $Body
        $report.stages[$Name] = [ordered]@{
            status = 'pass'
            elapsed_ms = [Math]::Round($watch.Elapsed.TotalMilliseconds, 1)
            detail = $detail
        }
        Write-Host ('[pass] ' + $Name + ' (' + [Math]::Round($watch.Elapsed.TotalMilliseconds, 1) + ' ms)')
    }
    catch {
        $report.stages[$Name] = [ordered]@{
            status = 'fail'
            elapsed_ms = [Math]::Round($watch.Elapsed.TotalMilliseconds, 1)
            error = $_.Exception.Message
        }
        Write-Host ('[fail] ' + $Name + ': ' + $_.Exception.Message)
        throw
    }
}
$previousTemp = $env:TEMP
$previousTmp = $env:TMP
$script:daemon = $null
$script:targetDir = $null
$script:cliExe = $null
$script:fixture = $null
$script:guiExe = $null
function Stop-SupervisedDaemons {
    # Only processes that appeared after this run took its snapshot.  A daemon that was already
    # running when the driver started is never touched, which is also what makes a preflight
    # refusal harmless: the snapshot and the live set are then identical, so nothing is stopped.
    # Membership is checked on pid, and a recycled pid that now carries one of these names is by
    # definition a process created after the snapshot, so it belongs to the launched daemon.
    $stopped = @()
    foreach ($stray in @(Get-Process -Name $siblingNames -ErrorAction SilentlyContinue)) {
        if ($preexistingSiblings.Contains($stray.Id)) { continue }
        $stopped += $stray.ProcessName + ':' + $stray.Id
        Stop-Quietly $stray.Id
    }
    return $stopped
}
try {
    $env:TEMP = $tempDir
    $env:TMP = $tempDir
    $null = Invoke-Stage 'preflight' {
        # The launcher is single-instance: a second copy hands its arguments to the window that is
        # already open and exits, so measuring it would time somebody else's process and report it
        # as ours.  The same reasoning covers the daemons -- indexing into an unrelated store is not
        # verification, and stopping one the user started would be damage.
        if (-not $SkipGui) {
            $live = @(Get-Process -Name 'OmniRepere' -ErrorAction SilentlyContinue)
            if ($live.Count -gt 0) {
                throw ('OmniRepere is already running (pid ' + (($live.Id) -join ', ') +
                    '); the launcher is single-instance. Close it, or pass -SkipGui.')
            }
        }
        $stale = @(Get-Process -Name $siblingNames -ErrorAction SilentlyContinue)
        if ($stale.Count -gt 0) {
            throw ('A backend daemon is already running (' +
                ((@($stale | ForEach-Object { $_.ProcessName + ':' + $_.Id })) -join ', ') +
                '); refusing to share an unrelated index. Stop it first.')
        }
        return [ordered]@{ host = $hostExe; log_dir = $logDir }
    }
    $null = Invoke-Stage 'rust-build' {
        $metadata = Invoke-Tool -FilePath 'cargo' -Name 'cargo-metadata' `
            -Arguments @('metadata', '--format-version', '1', '--no-deps')
        if ($metadata.exit -ne 0) { throw "cargo metadata failed ($($metadata.exit)): $($metadata.error)" }
        # Picked out of the JSON rather than parsed whole: the value is one short string and the
        # document is not worth materialising for it.  The capture is still JSON-escaped, so the
        # doubled separators have to be collapsed before the path is used -- an earlier revision
        # joined and reported `D:\\workspace\\...\\_tmp\target`, which only worked because Windows
        # tolerates a repeated separator.
        $target = ([regex]::Match($metadata.output, '"target_directory"\s*:\s*"((?:[^"\\]|\\.)*)"')).Groups[1].Value
        if (-not $target) { throw 'cargo metadata reported no target_directory.' }
        $target = $target -replace '\\(["\\/])', '$1'
        $script:targetDir = $target.Replace('/', '\')
        if (-not [IO.Path]::IsPathRooted($script:targetDir)) {
            throw "cargo metadata reported a target_directory that is not rooted: $script:targetDir"
        }
        $build = Invoke-Tool -FilePath 'cargo' -TimeoutSeconds 3600 -Name 'cargo-build' `
            -Arguments @('build', '--release', '-p', 'ps-daemon', '-p', 'ps-queryd', '-p', 'ps-indexd', '-p', 'ps-cli')
        if ($build.exit -ne 0) { throw "cargo build failed ($($build.exit)). See $($build.stderr_path)" }
        $script:cliExe = Join-Path $script:targetDir 'release/ps.exe'
        $daemonExe = Join-Path $script:targetDir 'release/personal-searchd.exe'
        foreach ($required in @($script:cliExe, $daemonExe)) {
            if (-not (Test-Path -LiteralPath $required)) { throw "Build produced no executable: $required" }
        }
        return [ordered]@{ target_directory = $script:targetDir; daemon = $daemonExe; cli = $script:cliExe }
    }
    $null = Invoke-Stage 'fixture' {
        $prepare = Invoke-Tool -FilePath $hostExe -Name 'prepare-fixture' -TimeoutSeconds 1800 `
            -Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File',
                (Join-Path $PSScriptRoot 'Prepare-Fixture.ps1'), '-Count', $Count)
        if ($prepare.exit -ne 0) { throw "Prepare-Fixture failed ($($prepare.exit)): $($prepare.error)" }
        $path = ([regex]::Match($prepare.output, 'FIXTURE=(.+)')).Groups[1].Value.Trim()
        if (-not $path -or -not (Test-Path -LiteralPath $path)) { throw "Prepare-Fixture reported no readable fixture (got '$path')." }
        $script:fixture = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
        if (-not $script:fixture.pipe_endpoint) { throw 'fixture.json has no pipe_endpoint; Prepare-Fixture is out of date.' }
        return [ordered]@{ fixture = $path; corpus = $script:fixture.corpus; endpoint = $script:fixture.endpoint }
    }
    $null = Invoke-Stage 'daemon' {
        $daemonExe = Join-Path $script:targetDir 'release/personal-searchd.exe'
        $script:daemon = Start-Process -FilePath $daemonExe `
            -ArgumentList (Format-NativeArg $script:fixture.config) -WorkingDirectory $repo `
            -WindowStyle Hidden -PassThru `
            -RedirectStandardOutput (Join-Path $logDir 'daemon.out.txt') `
            -RedirectStandardError (Join-Path $logDir 'daemon.err.txt')
        return [ordered]@{ pid = $script:daemon.Id; exe = $daemonExe; endpoint = $script:fixture.pipe_endpoint }
    }
    $null = Invoke-Stage 'ping' {
        # Capped by attempt count as well as by time: a daemon that never answers must not spin for
        # the whole deadline.  Each answer is non-empty by construction ("pong server=...").
        $answer = Wait-Until -What 'daemon ping' -TimeoutSeconds 60 -MaximumAttempts 60 -Test {
            $ping = Invoke-Tool -FilePath $script:cliExe -Name 'ping' -TimeoutSeconds 20 `
                -Arguments @($script:fixture.config, 'ping')
            if ($ping.exit -ne 0) { throw "ping exited $($ping.exit): $($ping.error.Trim())" }
            $ping.output.Trim()
        }
        return [ordered]@{ reply = $answer }
    }
    $null = Invoke-Stage 'index' {
        $scan = Invoke-Tool -FilePath $script:cliExe -Name 'index' -TimeoutSeconds 3600 `
            -Arguments @($script:fixture.config, 'index', $script:fixture.corpus)
        if ($scan.exit -ne 0) { throw "index failed ($($scan.exit)): $($scan.error.Trim())" }
        $files = ([regex]::Match($scan.output, 'indexed\s+(\d+)\s+files')).Groups[1].Value
        if (-not $files) { throw "index output reported no file count: $($scan.output.Trim())" }
        return [ordered]@{ reported_files = [int64]$files; output_path = $scan.stdout_path }
    }
    $null = Invoke-Stage 'indexed' {
        # The scan answers before the writers have caught up, so the count is polled rather than
        # trusted.  Budget scales with corpus size and stays bounded.
        #
        # What gets polled is the backends' own document counts plus the queue depth.  The per-root
        # `files=` figure is a live-indexer counter: it stays at 0 until a reconcile pass has
        # finished, and reads 0 outright for a root this daemon is not watching, so waiting on it
        # can spend the entire budget on an index that completed seconds earlier.  `heavy=` is
        # reported rather than waited for because heavy work is deferred by policy, so a non-zero
        # figure there is not by itself a stalled index.
        $budget = [Math]::Min(3600, 300 + 30 * [Math]::Ceiling($Count / 1000))
        $summary = 'index paused=(\S+) object_docs=(\d+) content_docs=(\d+) pending=(\d+) heavy=(\d+)'
        $settled = Wait-Until -What 'index catch-up' -TimeoutSeconds $budget -PollMilliseconds 2000 -Test {
            $status = Invoke-Tool -FilePath $script:cliExe -Name 'index-status' -TimeoutSeconds 60 `
                -Arguments @($script:fixture.config, 'index-status')
            if ($status.exit -ne 0) { throw "index-status exited $($status.exit): $($status.error.Trim())" }
            $head = [regex]::Match($status.output, $summary)
            if (-not $head.Success) { throw "index-status printed no summary line: $($status.output.Trim())" }
            if ([int64]$head.Groups[2].Value -lt $Count) {
                throw "indexed $($head.Groups[2].Value) of $Count objects (paused=$($head.Groups[1].Value))"
            }
            if ([int64]$head.Groups[3].Value -lt $Count) {
                throw "indexed $($head.Groups[3].Value) of $Count content documents"
            }
            if ([int64]$head.Groups[4].Value -ne 0) { throw "$($head.Groups[4].Value) changes are still queued" }
            $status.output.Trim()
        }
        $final = [regex]::Match($settled, $summary)
        return [ordered]@{
            object_docs = [int64]$final.Groups[2].Value
            content_docs = [int64]$final.Groups[3].Value
            pending = [int64]$final.Groups[4].Value
            heavy = [int64]$final.Groups[5].Value
            indexed_at_least = $Count
            status = $settled
        }
    }
    $null = Invoke-Stage 'search' {
        # Built from code points instead of source bytes: a driver that queries Chinese must not
        # depend on how this file happened to be saved or on a child console code page.
        $terms = @('alpha', 'bravo', 'charlie',
            (-join @([char]0x4E2D, [char]0x6587, [char]0x6587, [char]0x6863)),
            (-join @([char]0x9879, [char]0x76EE, [char]0x8D44, [char]0x6599)))
        $slugs = @('alpha', 'bravo', 'charlie', 'han-a', 'han-b')
        $hits = [ordered]@{}
        for ($i = 0; $i -lt $terms.Count; $i++) {
            $term = $terms[$i]
            $slug = $slugs[$i]
            $hits[$slug] = Wait-Until -What "search '$slug'" -TimeoutSeconds 180 -PollMilliseconds 1000 -MaximumAttempts 60 -Test {
                $result = Invoke-Tool -FilePath $script:cliExe -Name ('search-' + $slug) -TimeoutSeconds 60 `
                    -Arguments @($script:fixture.config, 'search', $term, '--top-k', '5')
                if ($result.exit -ne 0) { throw "search exited $($result.exit): $($result.error.Trim())" }
                $match = [regex]::Match($result.output, '(?m)^generation=(\d+) n=(\d+)')
                if (-not $match.Success) { throw "search output had no result header: $($result.output.Trim())" }
                if ([int64]$match.Groups[2].Value -lt 1) { throw "search '$slug' returned no hits" }
                [ordered]@{ term = $term; generation = [int64]$match.Groups[1].Value; n = [int64]$match.Groups[2].Value }
            }
        }
        return $hits
    }
    if (-not $SkipGui) {
        # Deliberately before the daemon stops: the measurement asks the launcher to answer real
        # queries over the fixture endpoint, and a stopped backend would only prove that the GUI can
        # fail to find things.
        $null = Invoke-Stage 'gui-build' {
            $build = Invoke-Tool -FilePath $hostExe -Name 'gui-build' -TimeoutSeconds 3600 `
                -Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File',
                    (Join-Path $PSScriptRoot 'Build.ps1'), '-Tag', $Tag)
            if ($build.exit -ne 0) { throw "GUI build failed ($($build.exit)). See $logDir" }
            $script:guiExe = ([regex]::Match($build.output, 'GUI_EXE=(.+)')).Groups[1].Value.Trim()
            if (-not $script:guiExe -or -not (Test-Path -LiteralPath $script:guiExe)) {
                throw "Build.ps1 reported no readable executable (got '$script:guiExe')."
            }
            return [ordered]@{ exe = $script:guiExe }
        }
        $null = Invoke-Stage 'gui-measure' {
            $measureArguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File',
                (Join-Path $PSScriptRoot 'Measure.ps1'), '-Exe', $script:guiExe,
                '-Endpoint', $script:fixture.pipe_endpoint, '-Rounds', $Rounds, '-Tag', $Tag,
                '-IdleSeconds', $IdleSeconds)
            if ($Diagnostics) { $measureArguments += '-Diagnostics' }
            $measure = Invoke-Tool -FilePath $hostExe -Name 'gui-measure' -TimeoutSeconds 3600 -Arguments $measureArguments
            $reportPath = ([regex]::Match($measure.output, 'GUI_REPORT=(.+)')).Groups[1].Value.Trim()
            if (-not $reportPath -or -not (Test-Path -LiteralPath $reportPath)) {
                throw "Measure.ps1 produced no report (exit $($measure.exit)): $($measure.error.Trim())"
            }
            $gui = Get-Content -LiteralPath $reportPath -Raw | ConvertFrom-Json
            $report.gui = $gui
            if (-not $gui.success) { throw "GUI measurement failed: $($gui.error)" }
            return [ordered]@{ report = $reportPath; rounds = [int]$gui.rounds }
        }
    }
    $null = Invoke-Stage 'stop' {
        $stop = Invoke-Tool -FilePath $script:cliExe -Name 'stop' -TimeoutSeconds 30 -Arguments @($script:fixture.config, 'stop')
        if ($stop.exit -ne 0) { throw "stop failed ($($stop.exit)): $($stop.error.Trim())" }
        if (-not $script:daemon.WaitForExit(15000)) { throw 'daemon survived a graceful stop.' }
        return [ordered]@{
            graceful = $true
            supervised_children_stopped = @(Stop-SupervisedDaemons)
        }
    }
    $report.success = $true
}
catch {
    $report.error = $_.Exception.Message
    throw
}
finally {
    if ($null -ne $script:daemon -and -not $script:daemon.HasExited) { Stop-Quietly $script:daemon.Id }
    $report.leftover_daemons_stopped = @(Stop-SupervisedDaemons)
    # A launcher left behind (for instance because this driver was killed while Measure.ps1 was
    # running) is reported and left alone: it may be the user's own window, and the next run's
    # preflight will refuse it loudly rather than close it silently.
    $report.leftover_launchers = @(@(Get-Process -Name 'OmniRepere' -ErrorAction SilentlyContinue |
        ForEach-Object { 'OmniRepere:' + $_.Id }))
    $report.finished_at = (Get-Date).ToString('o')
    $report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $runJson -Encoding utf8
    Write-Output "RUN=$runJson"
    # `$env:X = $null` writes an empty string, which a child reads as "a value was supplied";
    # variables that were absent before the run have to be absent afterwards.
    foreach ($restore in @(@{ name = 'TEMP'; value = $previousTemp }, @{ name = 'TMP'; value = $previousTmp })) {
        if ($null -eq $restore.value) {
            Remove-Item -LiteralPath ('Env:\' + $restore.name) -ErrorAction SilentlyContinue
        }
        else {
            Set-Item -LiteralPath ('Env:\' + $restore.name) -Value $restore.value
        }
    }
}
