$ErrorActionPreference = 'Stop'
# Regression tests for Measure-GuiBuildLog, the counter behind the "warnings" field in build.json.
# A warning count is a claim about the Definition of Done, so these cases come from what this
# toolchain was measured to emit rather than from what an English-only pattern hopes for: cl on this
# Chinese host writes "warnprobe.cpp(3): warning C4244: <localised text>" in GBK bytes, and MSBuild
# writes "warnprobe.proj(3,5): warning MSB9999: <localised text>".  The count has to survive that.
#
#   pwsh -NoProfile -File tools/gui-verify/BuildLogTests.ps1
. (Join-Path $PSScriptRoot 'BuildLog.ps1')
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$run = Join-Path $repo ('_tmp/tests/gui-verify/build-log/' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $run | Out-Null
$gbk = [Text.Encoding]::GetEncoding(936)
$ascii = [Text.Encoding]::ASCII
function Get-Json($Value) { $Value | ConvertTo-Json -Compress -Depth 5 }
function Test-Case([string]$Name, $Expected, [byte[]]$Bytes) {
    $path = Join-Path $run ($Name + '.log')
    [IO.File]::WriteAllBytes($path, $Bytes)
    $want = Get-Json $Expected
    $got = Get-Json (Measure-GuiBuildLog -Path $path)
    if ($want -ceq $got) { return $true }
    Write-Output ('FAIL ' + $Name)
    Write-Output ('  want ' + $want)
    Write-Output ('  got  ' + $got)
    return $false
}
$cases = @()
$cases += @{ name = 'english_two_warnings_are_counted_and_aggregated';
    bytes = $ascii.GetBytes('  MainWindow.cpp' + [char]13 + [char]10 + '  MainWindow.cpp(120): warning C4244: conversion' + [char]13 + [char]10 + '  foo.obj : warning LNK4006: symbol' + [char]13 + [char]10)
    expect = [ordered]@{ warnings = 2; warning_codes = [ordered]@{ C4244 = 1; LNK4006 = 1 }; compiled_units = 1 } }
$cases += @{ name = 'chinese_host_log_with_english_severity_is_counted';
    bytes = $gbk.GetBytes('  MainWindow.cpp' + [char]13 + [char]10 + '  MainWindow.cpp(120): warning C4244: ' + [char]0x4ECE + [char]0x8F6C + [char]0x6362 + [char]0x5230 + ' double ' + [char]0x8F6C + [char]0x6362 + [char]0x5230 + ' int ' + [char]0xFF0C + [char]0x53EF + [char]0x80FD + [char]0x4E22 + [char]0x5931 + [char]0x6570 + [char]0x636E + [char]13 + [char]10 + [char]0x6B63 + [char]0x5728 + [char]0x751F + [char]0x6210 + [char]0x4EE3 + [char]0x7801 + [char]13 + [char]10)
    expect = [ordered]@{ warnings = 1; warning_codes = [ordered]@{ C4244 = 1 }; compiled_units = 1 } }
$cases += @{ name = 'chinese_log_without_warnings_reports_zero';
    bytes = $gbk.GetBytes([char]0x6B63 + [char]0x5728 + [char]0x751F + [char]0x6210 + [char]0x4EE3 + [char]0x7801 + ' C4244 LNK4006 MSB8012 NU1701' + [char]13 + [char]10)
    expect = [ordered]@{ warnings = 0; warning_codes = [ordered]@{}; compiled_units = 0 } }
$cases += @{ name = 'empty_log_reports_zero'; bytes = @();
    expect = [ordered]@{ warnings = 0; warning_codes = [ordered]@{}; compiled_units = 0 } }
$cases += @{ name = 'repeated_warning_code_aggregates';
    bytes = $ascii.GetBytes(('  x.cpp(1): warning C4101: unreferenced' + [char]13 + [char]10) * 3)
    expect = [ordered]@{ warnings = 3; warning_codes = [ordered]@{ C4101 = 3 }; compiled_units = 0 } }
$cases += @{ name = 'restore_warning_code_is_counted';
    bytes = $ascii.GetBytes('  pkg.csproj : warning NU1701: Package was restored using .NETFramework' + [char]13 + [char]10)
    expect = [ordered]@{ warnings = 1; warning_codes = [ordered]@{ NU1701 = 1 }; compiled_units = 0 } }
$cases += @{ name = 'translated_severity_word_is_a_documented_blind_spot';
    bytes = $gbk.GetBytes('  MainWindow.cpp(120): ' + [char]0x8B66 + [char]0x544A + ' C4244: ' + [char]0x8F6C + [char]0x6362 + [char]13 + [char]10)
    expect = [ordered]@{ warnings = 0; warning_codes = [ordered]@{}; compiled_units = 0 } }
$cases += @{ name = 'up_to_date_localised_log_reports_zero_compiled_units';
    bytes = $gbk.GetBytes([char]0x6240 + [char]0x6709 + [char]0x9879 + [char]0x76EE + [char]0x5747 + [char]0x662F + [char]0x6700 + [char]0x65B0 + [char]0x7684 + [char]13 + [char]10)
    expect = [ordered]@{ warnings = 0; warning_codes = [ordered]@{}; compiled_units = 0 } }
$cases += @{ name = 'compile_lines_count_authored_and_generated_units';
    bytes = $ascii.GetBytes('  MainWindow.cpp' + [char]13 + [char]10 + '  insights\RowReconcileChecks.cpp' + [char]13 + [char]10 + '  XamlTypeInfo.g.cpp' + [char]13 + [char]10 + '  ps-gui-native.vcxproj -> bin\OmniRepere.exe' + [char]13 + [char]10 + '  Link' + [char]13 + [char]10)
    expect = [ordered]@{ warnings = 0; warning_codes = [ordered]@{}; compiled_units = 3 } }
# Encoding.  The driver is runnable from Windows PowerShell 5.1 and from PowerShell 7, and their ">
# file" redirection writes UTF-16LE-with-BOM and UTF-8 respectively.  A reader that assumed one byte
# per character read the UTF-16 form as text with a NUL between every character, matched nothing, and
# reported "0 warnings, 0 compiled units" for a log it had not read at all -- measured on
# _tmp/build/gui/audit1022g/Release/build.log on 2026-10-22.  These cases pin the four shapes down.
$warningLog = '  MainWindow.cpp' + [char]13 + [char]10 + '  MainWindow.cpp(120): warning C4244: conversion' + [char]13 + [char]10
$warningExpect = [ordered]@{ warnings = 1; warning_codes = [ordered]@{ C4244 = 1 }; compiled_units = 1 }
$utf16Le = [Text.Encoding]::Unicode.GetBytes($warningLog)
$cases += @{ name = 'utf16le_with_bom_is_counted';
    bytes = [byte[]]([byte[]]@(0xFF, 0xFE) + $utf16Le)
    expect = $warningExpect }
$cases += @{ name = 'utf16le_without_bom_is_counted';
    bytes = $utf16Le
    expect = $warningExpect }
$cases += @{ name = 'utf16be_with_bom_is_counted';
    bytes = [byte[]]([byte[]]@(0xFE, 0xFF) + [Text.Encoding]::BigEndianUnicode.GetBytes($warningLog))
    expect = $warningExpect }
$cases += @{ name = 'utf8_with_bom_is_counted';
    bytes = [byte[]]([byte[]]@(0xEF, 0xBB, 0xBF) + [Text.Encoding]::UTF8.GetBytes($warningLog))
    expect = $warningExpect }
$cases += @{ name = 'utf8_bom_does_not_swallow_first_compile_line';
    bytes = [byte[]]([byte[]]@(0xEF, 0xBB, 0xBF) + [Text.Encoding]::UTF8.GetBytes('  MainWindow.cpp' + [char]13 + [char]10))
    expect = [ordered]@{ warnings = 0; warning_codes = [ordered]@{}; compiled_units = 1 } }
$passed = 0
$failed = 0
foreach ($case in $cases) {
    if (Test-Case -Name $case.name -Expected $case.expect -Bytes $case.bytes) { $passed = $passed + 1 }
    else { $failed = $failed + 1 }
}
# An encoding the sniff cannot settle on must stop the run, not return zeroes.  This is the shape that
# would otherwise have been read as a clean build: NULs spread evenly over both halves, so no byte order
# wins and the byte-preserving decode still carries them.
$undecodable = Join-Path $run 'undecodable.log'
[IO.File]::WriteAllBytes($undecodable, [byte[]]@(0x41, 0x00, 0x00, 0x42))
$refused = $false
try { $null = Measure-GuiBuildLog -Path $undecodable }
catch { $refused = $true }
if ($refused) { $passed = $passed + 1 }
else {
    $failed = $failed + 1
    Write-Output 'FAIL undecodable_encoding_refuses_to_report_a_count'
}
Write-Output ('BUILDLOG_RUN=' + $run)
if ($failed) { throw ('BUILDLOGTESTS failed=' + $failed + ' passed=' + $passed) }
Write-Output ('BUILDLOGTESTS passed=' + $passed + ' seed=' + (Get-Random -Maximum 2147483647))
