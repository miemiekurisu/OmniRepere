$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$run = Join-Path $repo ('_tmp/tests/gui-native/row-reconcile/' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $run | Out-Null
$tempDir = Join-Path $run 'temp'
New-Item -ItemType Directory -Path $tempDir | Out-Null
$locator = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
# Same guard as Build.ps1: without the variable the locator path quietly becomes relative, and the
# failure then reads as an unresolvable command rather than as a missing Visual Studio installer.
if (-not (Test-Path -LiteralPath $locator)) { throw 'Visual Studio Installer/vswhere.exe is required.' }
$msbuild = @(& $locator -latest -products '*' -requires Microsoft.Component.MSBuild -find 'MSBuild\**\Bin\MSBuild.exe') | Select-Object -First 1
if (-not $msbuild) { throw 'MSBuild is required.' }
$previousTemp = $env:TEMP
$previousTmp = $env:TMP
try {
    $env:TEMP = $tempDir
    $env:TMP = $tempDir
    & $msbuild (Join-Path $repo 'apps/ps-gui-native/tests/RowReconcileTests.vcxproj') `
        -nologo -v:minimal -nodeReuse:false -m:1 -p:Configuration=Release -p:Platform=x64 `
        "-p:OutDir=$run/bin/" "-p:IntDir=$run/obj/" *> (Join-Path $run 'build.log')
    if ($LASTEXITCODE -ne 0) { Get-Content (Join-Path $run 'build.log'); throw 'Unit build failed.' }
    & (Join-Path $run 'bin/RowReconcileTests.exe') | Tee-Object -FilePath (Join-Path $run 'test.log')
    if ($LASTEXITCODE -ne 0) { throw 'Row reconciliation tests failed.' }
    Write-Output "UNIT_RUN=$run"
}
finally {
    # `$env:X = $null` writes an empty string, which a child reads as "a value was supplied", so a
    # variable that was absent before the run has to be absent afterwards.  Same reasoning as in
    # Run.ps1 and Measure.ps1.
    foreach ($restore in @(@{ name = 'TEMP'; value = $previousTemp }, @{ name = 'TMP'; value = $previousTmp })) {
        if ($null -eq $restore.value) {
            Remove-Item -LiteralPath ('Env:\' + $restore.name) -ErrorAction SilentlyContinue
        }
        else {
            Set-Item -LiteralPath ('Env:\' + $restore.name) -Value $restore.value
        }
    }
}
