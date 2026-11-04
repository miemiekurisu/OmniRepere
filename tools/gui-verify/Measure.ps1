param(
    [Parameter(Mandatory=$true)][string]$Exe,
    [Parameter(Mandatory=$true)][string]$Endpoint,
    [ValidateRange(5, 50)][int]$Rounds = 20,
    [ValidatePattern('^[a-zA-Z0-9_-]{1,48}$')][string]$Tag = 'current',
    [switch]$Diagnostics,
    # Memory is reported per posture, so the number has to say how long the window had been shut
    # before it was taken.  Zero samples immediately after hiding, which is a reading of the moment
    # the window went away rather than of the idle process.
    [ValidateRange(0, 120)][int]$IdleSeconds = 5,
    # The fixture vocabulary has to exist in the index.  A synthetic corpus answers
    # alpha/bravo/charlie; a real E2E library answers IMG_/DSC_/photo names.  An unpassable
    # fixture is a harness defect rather than a product regression, so the vocabulary is an
    # input now.  Run this file with pwsh: Windows PowerShell 5.1 decodes a BOM-less script
    # as ANSI and mangles the Chinese literals in the defaults below.
    [Parameter()][string[]]$FixtureTerms = @('alpha', 'bravo', 'charlie'),
    [Parameter()][string[]]$RoundTerms = @('bravo', 'charlie', 'alpha', '中文文档', '项目资料'),
    [Parameter()][string[]]$RapidTerms = @('a', 'al', 'alp', 'alph', 'alpha', 'bravo', 'charlie'),
    [Parameter()][string]$FinalTerm = '项目资料'
)
$ErrorActionPreference = 'Stop'
function Get-Sha256([string]$Path) {
    # Same reason as in Build.ps1: a host without Get-FileHash must not turn a measurement that ran
    # end to end into a failure at the moment it writes the report.
    $stream = [IO.File]::OpenRead($Path)
    try {
        [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($stream)).Replace('-', '')
    }
    finally {
        $stream.Dispose()
    }
}
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$run = Join-Path $repo ('_tmp/bench-results/gui/' + $Tag + '-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path (Join-Path $run 'temp') | Out-Null
$exePath = (Resolve-Path -LiteralPath $Exe).Path
$previousTemp = $env:TEMP
$previousTmp = $env:TMP
$previousEndpoint = $env:PS_GUI_ENDPOINT
$previousDiag = $env:OMNIREPERE_GUI_DIAG
$process = $null
$report = [ordered]@{success=$false; exe=$exePath; sha256=(Get-Sha256 $exePath); endpoint=$Endpoint; diagnostics=[bool]$Diagnostics; os=[Environment]::OSVersion.VersionString; rounds=$Rounds; samples=@(); note='Query timings include UIA service and polling cost; not physical display latency.'}
function Percentile($values, [double]$q) {
    $sorted = @($values | Sort-Object)
    if ($sorted.Count -eq 0) { throw 'No timing samples.' }
    return $sorted[[Math]::Max(0, [int][Math]::Ceiling($sorted.Count * $q) - 1)]
}
function Summary($values) {
    return [ordered]@{count=@($values).Count; p50=(Percentile $values 0.5); p95=(Percentile $values 0.95); p99=(Percentile $values 0.99); max=($values | Measure-Object -Maximum).Maximum}
}
try {
    $env:TEMP = Join-Path $run 'temp'
    $env:TMP = $env:TEMP
    $env:PS_GUI_ENDPOINT = $Endpoint
    if ($Diagnostics) { $env:OMNIREPERE_GUI_DIAG = Join-Path $run 'gui.log' } else { Remove-Item Env:OMNIREPERE_GUI_DIAG -ErrorAction SilentlyContinue }
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
    Add-Type -LiteralPath (Join-Path $PSScriptRoot 'Native.cs')
    $A = [System.Windows.Automation.AutomationElement]
    $desc = [System.Windows.Automation.TreeScope]::Descendants
    $children = [System.Windows.Automation.TreeScope]::Children
    $itemCondition = [System.Windows.Automation.PropertyCondition]::new($A::ControlTypeProperty, [System.Windows.Automation.ControlType]::ListItem)
    function ById($parent, [string]$id) {
        return $parent.FindFirst($desc, [System.Windows.Automation.PropertyCondition]::new($A::AutomationIdProperty, $id))
    }
    function WaitVisible([bool]$visible) {
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while ($watch.ElapsedMilliseconds -lt 3000) {
            if ([GuiVerify.Native]::IsWindowVisible($hwnd) -eq $visible) { return $watch.Elapsed.TotalMilliseconds }
            Start-Sleep -Milliseconds 1
        }
        throw "Window visibility did not become $visible."
    }
    $process = Start-Process -FilePath $exePath -WorkingDirectory (Split-Path $exePath) -WindowStyle Hidden -PassThru
    $report.pid = $process.Id
    $startup = [Diagnostics.Stopwatch]::StartNew()
    $hwnd = [IntPtr]::Zero
    while ($hwnd -eq [IntPtr]::Zero -and $startup.ElapsedMilliseconds -lt 30000) {
        if ($process.HasExited) { throw 'Test GUI exited before window creation (possibly redirected to another instance).' }
        $hwnd = [GuiVerify.Native]::FindLauncher($process.Id)
        Start-Sleep -Milliseconds 10
    }
    if ($hwnd -eq [IntPtr]::Zero) { throw 'Test GUI did not create a launcher window.' }
    $report.startup_window_ms = $startup.Elapsed.TotalMilliseconds
    [GuiVerify.Native]::Toggle($hwnd)
    $report.first_show_visible_ms = WaitVisible $true
    Start-Sleep -Milliseconds 200
    [GuiVerify.Native]::Toggle($hwnd)
    $null = WaitVisible $false
    $showSamples = @()
    $queueSamples = @()
    for ($i = 0; $i -lt 12; $i++) {
        Start-Sleep -Milliseconds 60
        $queueSamples += [GuiVerify.Native]::Ping($hwnd)
        [GuiVerify.Native]::Toggle($hwnd)
        $showSamples += WaitVisible $true
        Start-Sleep -Milliseconds 100
        [GuiVerify.Native]::Toggle($hwnd)
        $null = WaitVisible $false
    }
    $report.show_visible_ms = Summary $showSamples
    $report.ui_queue_ms = Summary $queueSamples
    [GuiVerify.Native]::Toggle($hwnd)
    $null = WaitVisible $true
    $window = $A::FromHandle($hwnd)
    $box = ById $window 'SearchBox'
    if ($null -eq $box) { throw 'SearchBox missing from test GUI automation tree.' }
    $value = $box.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
    function Query([string]$term) {
        $watch = [Diagnostics.Stopwatch]::StartNew()
        $value.SetValue($term)
        $setMs = $watch.Elapsed.TotalMilliseconds
        do {
            $list = ById $window 'ResultList'
            if ($null -ne $list) {
                $first = $list.FindFirst($children, $itemCondition)
                if ($null -ne $first -and -not $first.Current.IsOffscreen -and
                    $first.Current.Name.StartsWith($term, [StringComparison]::OrdinalIgnoreCase)) {
                    return [ordered]@{term=$term; query_to_matching_row_ms=$watch.Elapsed.TotalMilliseconds; set_value_ms=$setMs}
                }
            }
            Start-Sleep -Milliseconds 2
        } while ($watch.ElapsedMilliseconds -lt 5000)
        throw "No current visible row for fixture query '$term'."
    }
    $report.first_query = Query $FixtureTerms[0]
    for ($f = 1; $f -lt $FixtureTerms.Count; $f++) { $null = Query $FixtureTerms[$f] }
    $terms = @($RoundTerms)
    for ($i = 0; $i -lt $Rounds; $i++) {
        $report.samples += Query $terms[$i % $terms.Count]
        Start-Sleep -Milliseconds 100
    }
    $report.query_to_matching_row_ms = Summary @($report.samples | ForEach-Object { $_.query_to_matching_row_ms })
    $report.set_value_ms = Summary @($report.samples | ForEach-Object { $_.set_value_ms })
    # No wait between edits: a later answer must win even while older queries are in flight.
    foreach ($term in $RapidTerms) { $value.SetValue($term) }
    $null = Query $FinalTerm
    Start-Sleep -Milliseconds 300
    $list = ById $window 'ResultList'
    $rows = $list.FindAll($children, $itemCondition)
    if ($rows.Count -eq 0) { throw 'Rapid input left no results.' }
    $checked = [Math]::Min(7, $rows.Count)
    # What a rapid-edit storm owes is that the card answers the LAST query, not that every row is a
    # prefix hit.  On a real library the semantic leg legitimately names rows whose file name does
    # not begin with the term, so demanding that of all seven was the harness testing the wrong thing
    # (it failed on a genuine photo library while the answers were correct).  The two claims that do
    # prove the point: the top row answers the final term, and no row survived that only answered one
    # of the superseded terms.  Case-insensitive because 'paranormal' really does match DSC_0001 /
    # Paranormal Activity, and a comparison that called that stale would be a false regression.
    $names = @($rows | ForEach-Object { [string]$_.Current.Name })
    if (-not $names[0].StartsWith($FinalTerm, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Final query never reached the top row (top row: '$($names[0])')."
    }
    foreach ($prior in @($RapidTerms | Where-Object { $_ -ne $FinalTerm })) {
        for ($i = 0; $i -lt $checked; $i++) {
            if ($names[$i].StartsWith($prior, [StringComparison]::OrdinalIgnoreCase)
                -and -not $names[$i].StartsWith($FinalTerm, [StringComparison]::OrdinalIgnoreCase)) {
                throw "Stale result survived final query ('$($names[$i])' only answered '$prior')."
            }
        }
    }
    $report.rapid_input_checked_rows = $checked
    $report.rows_at_last_query = $rows.Count
    $value.SetValue('')
    Start-Sleep -Milliseconds 100
    $list = ById $window 'ResultList'
    if ($null -ne $list -and -not $list.Current.IsOffscreen) { throw 'Empty query retained a visible result list.' }
    # Memory, in the two postures the audit asked to tell apart.  Sampling once with the launcher on
    # screen and once after it has been shut and left alone is the only way to see whether the
    # plateau belongs to what is on screen or to what the process keeps after it is asked to be
    # quiet -- one number after a query storm cannot answer that at all.
    $process.Refresh()
    $report.visible_idle_private_bytes = $process.PrivateMemorySize64
    $report.visible_idle_working_set_bytes = $process.WorkingSet64
    [GuiVerify.Native]::Toggle($hwnd)
    $null = WaitVisible $false
    if ($IdleSeconds -gt 0) { Start-Sleep -Seconds $IdleSeconds }
    $process.Refresh()
    $report.hidden_idle_private_bytes = $process.PrivateMemorySize64
    $report.hidden_idle_working_set_bytes = $process.WorkingSet64
    # Negative means the launcher gave memory back while it was hidden, which is the behaviour the
    # plateau claim would be wrong about; it is reported as it reads rather than clamped.
    $report.hidden_minus_visible_private_bytes =
        $report.hidden_idle_private_bytes - $report.visible_idle_private_bytes
    # Anything the launcher itself spawned, so a plateau attributed to the GUI is not quietly paid
    # for by a helper the GUI started.  PrivatePageCount is Win32_Process's byte figure.
    $report.child_processes = @(
        Get-CimInstance -ClassName Win32_Process -ErrorAction SilentlyContinue -Filter ("ParentProcessId=" + $process.Id) |
            ForEach-Object { [ordered]@{ name=$_.Name; process_id=$_.ProcessId; private_bytes=$_.PrivatePageCount } }
    )
    if ($Diagnostics) {
        $diagPath = Join-Path $run 'gui.log'
        $report.diagnostics_log_bytes = $(if (Test-Path -LiteralPath $diagPath) { (Get-Item -LiteralPath $diagPath).Length } else { 0 })
    }
    $process.Refresh()
    $report.private_bytes = $process.PrivateMemorySize64
    $report.working_set_bytes = $process.WorkingSet64
    $report.success = $true
}
catch {
    $report.error = $_.Exception.Message
    throw
}
finally {
    if ($null -ne $process -and -not $process.HasExited) { $process.Kill(); $null = $process.WaitForExit(5000) }
    $report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $run 'report.json') -Encoding utf8
    Write-Output "GUI_REPORT=$run/report.json"
    # Restoring with `$env:Name = $null` writes the empty string, and the launcher reads an empty
    # OMNIREPERE_GUI_DIAG or PS_GUI_ENDPOINT as "a value was supplied" -- a leakier finally than
    # leaving the variable alone.  What was absent before the run has to be absent after it.
    foreach ($restore in @(
        @{ name='TEMP'; value=$previousTemp },
        @{ name='TMP'; value=$previousTmp },
        @{ name='PS_GUI_ENDPOINT'; value=$previousEndpoint },
        @{ name='OMNIREPERE_GUI_DIAG'; value=$previousDiag })) {
        if ($null -eq $restore.value) {
            Remove-Item -LiteralPath ('Env:\' + $restore.name) -ErrorAction SilentlyContinue
        }
        else {
            Set-Item -LiteralPath ('Env:\' + $restore.name) -Value $restore.value
        }
    }
}
