param(
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [ValidateRange(1, 8)][int]$Jobs = 4,
    [string]$Tag = 'current',
    [switch]$Rebuild,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
# The log is measured by one helper so that BuildLogTests.ps1 exercises the code the driver runs.
. (Join-Path $PSScriptRoot 'BuildLog.ps1')
if ($Tag -notmatch '^[a-zA-Z0-9_-]{1,48}$') { throw 'Tag must be a short directory name.' }
function Get-Sha256([string]$Path) {
    # Not every Windows PowerShell host resolves Get-FileHash, and a build that has already linked
    # must not be reported as broken because this host cannot name a hashing cmdlet.  SHA256 ships
    # with the framework, so the hash is taken without depending on the host's module set.
    $stream = [IO.File]::OpenRead($Path)
    try {
        [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($stream)).Replace('-', '')
    }
    finally {
        $stream.Dispose()
    }
}
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$buildRoot = Join-Path $repo "_tmp/build/gui/$Tag/$Configuration"
$outDir = Join-Path $buildRoot 'bin/'
$objDir = Join-Path $buildRoot 'obj/'
$tempDir = Join-Path $buildRoot 'temp'
New-Item -ItemType Directory -Force -Path $outDir, $objDir, $tempDir | Out-Null
$locator = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
if (-not (Test-Path -LiteralPath $locator)) { throw 'Visual Studio Installer/vswhere.exe is required.' }
# vswhere lists the 32-bit host first, and a 32-bit MSBuild runs out of address space while it
# parses the C++ toolset's SARIF stream during a full Rebuild.  Prefer the 64-bit host and keep the
# 32-bit one only as the fallback for a toolset that ships no amd64 directory.
$msbuild = @(& $locator -latest -products '*' -requires Microsoft.Component.MSBuild -find 'MSBuild\**\Bin\amd64\MSBuild.exe') | Select-Object -First 1
if (-not $msbuild) {
    $msbuild = @(& $locator -latest -products '*' -requires Microsoft.Component.MSBuild -find 'MSBuild\**\Bin\MSBuild.exe') | Select-Object -First 1
}
if (-not $msbuild) { throw 'MSBuild was not found.' }
$project = Join-Path $repo 'apps/ps-gui-native/ps-gui-native.vcxproj'
$target = if ($Rebuild) { 'Rebuild' } else { 'Build' }
$log = Join-Path $buildRoot 'build.log'
# Explicit paths include NuGet/XAML intermediates; a clean checkout must not consume
# stale generated headers from the legacy project-local x64 directory.
$previousTemp = $env:TEMP
$previousTmp = $env:TMP
$restoreArguments = @()
if ($Offline) {
    $packageCache = Join-Path $env:USERPROFILE '.nuget/packages'
    if (-not (Test-Path -LiteralPath $packageCache)) { throw 'Offline NuGet cache is missing.' }
    $restoreArguments = @("-p:RestoreSources=$packageCache", '-p:NuGetAudit=false')
}
try {
    $env:TEMP = $tempDir
    $env:TMP = $tempDir
    & $msbuild $project -restore "-t:$target" "-m:$Jobs" -nodeReuse:false -nologo -v:minimal `
        "-p:Configuration=$Configuration" -p:Platform=x64 -p:Deployment=None `
        "-p:OutDir=$outDir" "-p:IntDir=$objDir" "-p:BaseIntermediateOutputPath=$objDir" `
        "-p:MSBuildProjectExtensionsPath=$objDir" @restoreArguments *> $log
    $buildExit = $LASTEXITCODE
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
Get-Content -LiteralPath $log -Tail 12
if ($buildExit -ne 0) { throw "GUI build failed ($buildExit). See $log" }
# A production build is expected to be warning-free, so the count is recorded beside the hash instead
# of being left for whoever opens build.log to tally by hand.  It is a count and not a gate: warnings
# raised inside NuGet-supplied headers are something to triage, not something to hide.
# The count is locale-independent and deliberately does not ask for English diagnostics.  An earlier
# revision set VSLANG=1033 and counted only a log whose bytes were all ASCII.  Measured here, VSLANG
# changed nothing at all -- cl produced byte-identical output with and without it -- so that gate threw
# away counts it could have taken.  What the toolset really does, and what Measure-GuiBuildLog relies
# on, is translate the text after the colon and leave the severity word and the diagnostic code alone.
$buildLog = Measure-GuiBuildLog -Path $log
$exe = Join-Path $outDir 'OmniRepere.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "Build produced no executable: $exe" }
[ordered]@{
    commit = (& git -C $repo rev-parse HEAD)
    dirty = [bool](@(& git -C $repo status --porcelain --untracked-files=normal).Count)
    configuration = $Configuration
    exe = $exe
    sha256 = (Get-Sha256 $exe)
    warnings = $buildLog.warnings
    warning_codes = $buildLog.warning_codes
    compiled_units = $buildLog.compiled_units
    built_at = (Get-Date).ToString('o')
} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $buildRoot 'build.json') -Encoding utf8
Write-Output "GUI_EXE=$exe"
