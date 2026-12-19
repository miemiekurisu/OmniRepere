[CmdletBinding()]
param(
    [string]$Configuration = 'Release',
    [string]$GuiBin,
    [string]$Tag = 'staging',
    # L2/VLM captions and L2-CLIP image vectors are opt-in: enabling them
    # during a full library scan serialises every photo through the VLM.
    # Watch mode written into the generated config.toml.  'journal' tails the
    # NTFS USN journal and falls back to native change notifications where a
    # volume has none, which is what a desktop launcher needs; 'slow' only
    # polls every poll_interval_secs and leaves a new file unsearchable for
    # minutes.  poll_interval_secs stays as the reconcile/fallback cadence.
    [ValidateSet('auto', 'poll', 'slow', 'journal')][string]$Watch = 'journal',
    [switch]$AdvancedAnalysis,
    # A new user has no model weights at all: the first run must show every
    # model as not downloaded so the in-app download page and mirror-URL
    # settings are the only way to get them.  Pointing this at an empty
    # directory stages exactly that state without touching the reference
    # library in `_tmp/models`.
    [string]$ModelsSource,
    # Copies models/runtime into the staged tree instead of junctioning the
    # shared _tmp stores.  Junctions are the fast path for local rebuilds; a
    # self-contained tree behaves like a green install and can be moved or
    # zipped as one directory.
    [switch]$SelfContained,
    # Keep the models/ and runtime/ directories already inside the staged tree
    # and refresh only the application payload.  This is the UAT layout the
    # product ships: one self-contained OmniRepere directory owns its weights,
    # llama.cpp runtime, index and previews, so a rebuild must never delete or
    # re-link them to a shared store outside the application directory.
    [switch]$PreserveStagedAssets
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
if ($Configuration -notin @('Debug', 'Release')) {
    throw "Configuration must be Debug or Release: $Configuration"
}
if (-not $GuiBin) {
    # Build.ps1's default tag is `current`; staging must consume that exact
    # output instead of a one-off tag that silently goes stale.
    $GuiBin = Join-Path $repo "_tmp\build\gui\current\$Configuration\bin"
}
# A relative -GuiBin is legal on the command line, but every payload path is
# derived from $GuiBin.Length against absolute FullName values.  Without this
# normalisation the relative prefix is stripped from absolute paths and the
# whole GUI payload lands under a bogus nested tree (observed: staging\...\tmp\
# build\gui\...\bin) while staging silently ships without OmniRepere.exe.
$GuiBin = [System.IO.Path]::GetFullPath($GuiBin)
$tmpRoot = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp'))
$out = [System.IO.Path]::GetFullPath((Join-Path $repo "_tmp\staging\OmniRepere\$Configuration"))
if (-not $out.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "staging output escaped _tmp: $out"
}

$guiExe = Join-Path $GuiBin 'OmniRepere.exe'
if (-not (Test-Path -LiteralPath $guiExe -PathType Leaf)) {
    throw "GUI binary missing: $guiExe (run tools/gui-verify/Build.ps1 first)"
}
$rustDir = Join-Path $repo ("_tmp\target\" + $Configuration.ToLowerInvariant())
$rustExes = @('personal-searchd.exe', 'personal-indexd.exe', 'personal-queryd.exe', 'ps.exe')
foreach ($name in $rustExes) {
    $path = Join-Path $rustDir $name
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Rust binary missing: $path (run the $Configuration cargo build first)"
    }
}

$stagedModels = Join-Path $out 'models'
$stagedRuntime = Join-Path $out 'runtime'
if ($PreserveStagedAssets) {
    # The staged tree is the source of truth for its own assets: a UAT session
    # may have downloaded weights, a model panel may have replaced one, and a
    # model download must stay inside the application directory.  Existing
    # directories are reused verbatim; only the payload is refreshed.
    foreach ($staged in @($stagedModels, $stagedRuntime)) {
        if (-not (Test-Path -LiteralPath $staged -PathType Container)) {
            throw "staging asset directory missing: $staged (run once without -PreserveStagedAssets to seed it)"
        }
    }
    $modelsSource = [System.IO.Path]::GetFullPath($stagedModels)
    $runtimeSource = [System.IO.Path]::GetFullPath($stagedRuntime)
}
else {
    $modelsSource = if ($ModelsSource) {
        [System.IO.Path]::GetFullPath($ModelsSource)
    } else {
        [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp\models'))
    }
    $runtimeSource = [System.IO.Path]::GetFullPath((Join-Path $repo '_tmp\runtime'))
    foreach ($source in @($modelsSource, $runtimeSource)) {
        if (-not $source.StartsWith($tmpRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "staging link target escaped _tmp: $source"
        }
        if (-not (Test-Path -LiteralPath $source -PathType Container)) {
            throw "staging payload source missing: $source"
        }
    }
}

# Junction-aware cleanup.  A staged tree may contain `models` and `runtime`
# junctions; Remove-Item -Recurse would walk through them and delete the real
# model store.  Reparse points are unlinked, never recursed into.

# A staged daemon keeps DirectML.dll and its own image mapped, so a rebuild
# cannot delete or overwrite those files.  When the file on disk is byte-for-byte
# the payload the source tree would install, keeping it in place is exactly the
# result a delete-then-copy would produce -- and it lets staging rebuild while
# the index holds the generation a UAT session must not lose.  A locked file
# whose contents differ is still a hard failure: silently keeping stale code
# would make the staged tree lie about what was built.
function Test-StagingPayloadIdentical {
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][string]$Source)
    if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) {
        return $false
    }
    $existing = Get-Item -LiteralPath $Path -Force
    $origin = Get-Item -LiteralPath $Source -Force
    if ($existing.Length -ne $origin.Length) {
        return $false
    }
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -eq
        (Get-FileHash -LiteralPath $Source -Algorithm SHA256).Hash
}

function Remove-StagingEntry {
    param([Parameter(Mandatory)][string]$Path)
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
        if ($item.PSIsContainer) {
            [System.IO.Directory]::Delete($Path, $false)
        }
        else {
            [System.IO.File]::Delete($Path)
        }
        return
    }
    if ($item.PSIsContainer) {
        foreach ($child in Get-ChildItem -LiteralPath $Path -Force) {
            Remove-StagingEntry -Path $child.FullName
        }
        Remove-Item -LiteralPath $Path -Force
        return
    }
    try {
        Remove-Item -LiteralPath $Path -Force
    }
    catch {
        $relative = $Path.Substring($out.Length + 1)
        foreach ($sourceRoot in @($GuiBin, $rustDir)) {
            $candidate = Join-Path $sourceRoot $relative
            if (Test-StagingPayloadIdentical -Path $Path -Source $candidate) {
                return
            }
        }
        throw ("cannot remove staged file that differs from the build: $Path -- " +
            $_.Exception.Message)
    }
}

function Install-StagingPayload {
    param([Parameter(Mandatory)][string]$Source, [Parameter(Mandatory)][string]$Destination)
    $parent = Split-Path -Parent $Destination
    if (-not (Test-Path -LiteralPath $parent -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    if (Test-Path -LiteralPath $Destination -PathType Leaf) {
        if (Test-StagingPayloadIdentical -Path $Destination -Source $Source) {
            return
        }
    }
    try {
        Copy-Item -LiteralPath $Source -Destination $Destination -Force
    }
    catch {
        throw ("cannot replace staged file while it is in use: $Destination -- " +
            $_.Exception.Message)
    }
}

# `OmniRepereNoHeap.*` are not payload: they are hard links onto `OmniRepere.*`
# synthesised after the payload copy.  While a staged GUI runs Windows refuses
# to unlink any hard link that points at a live image, so the pre-clean has to
# leave them alone.  The alias step below re-verifies their bytes against the
# freshly staged primary and still fails loudly on a stale alias, so the tree
# can never claim to be built from code it does not contain.
$aliasNames = @('OmniRepereNoHeap.exe', 'OmniRepereNoHeap.pri')
$aliasPrimaries = @('OmniRepere.exe', 'OmniRepere.pri')

if (Test-Path -LiteralPath $out) {
    foreach ($child in Get-ChildItem -LiteralPath $out -Force) {
        # `data` holds the index, databases and logs.  Rebuilding binaries and
        # assets must never discard the user's index, so it survives staging.
        if ($child.Name -eq 'data') { continue }
        # `tpa` is the user-owned FFmpeg/FFprobe drop folder.  A rebuild must
        # never delete tools the operator placed there, and the package step
        # excludes it from release archives.
        if ($child.Name -eq 'tpa') { continue }
        if ($PreserveStagedAssets -and $child.Name -in @('models', 'runtime')) { continue }
        if ($child.Name -in $aliasNames) { continue }
        Remove-StagingEntry -Path $child.FullName
    }
}
else {
    New-Item -ItemType Directory -Force -Path $out | Out-Null
}

# A fresh staging tree gets the drop-folder explanation, never a binary: the
# release does not redistribute FFmpeg.  An existing README is left alone so a
# rebuild cannot overwrite the operator's notes.
$tpaDir = Join-Path $out 'tpa'
if (-not (Test-Path -LiteralPath $tpaDir)) {
    New-Item -ItemType Directory -Force -Path $tpaDir | Out-Null
}
$tpaReadme = Join-Path $tpaDir 'README.txt'
if (-not (Test-Path -LiteralPath $tpaReadme)) {
    Set-Content -LiteralPath $tpaReadme -Encoding utf8 -Value @'
将 ffmpeg.exe 和 ffprobe.exe 直接放在此目录即可。
只识别这一层，不需要 bin 子目录。
不需要视频分析时可以删除其中的程序，不影响文件名、路径和全文搜索。
'@
}

# Copy the payload file by file so a file the running daemon holds open is
# skipped when (and only when) it already carries the exact bytes being built.
$payloadFiles = Get-ChildItem -LiteralPath $GuiBin -Recurse -File -Force |
    Where-Object { $_.Extension -notin @('.pdb', '.ilk', '.exp', '.lib') }
foreach ($payloadFile in $payloadFiles) {
    $relative = $payloadFile.FullName.Substring($GuiBin.Length + 1)
    Install-StagingPayload -Source $payloadFile.FullName -Destination (Join-Path $out $relative)
}
foreach ($name in $rustExes) {
    Install-StagingPayload -Source (Join-Path $rustDir $name) -Destination (Join-Path $out $name)
}

# PDB/ILK/EXP/LIB are build debris and make a staged app look like a build
# tree. Runtime payload (DLL/PRI/XBF/WinMD/locales) stays intact.
# Extension filtering is explicit: Windows PowerShell 5.1's -Include only
# matches the leaf of a wildcard path and silently copied nothing (or, with
# -Recurse, behaved differently across hosts) -- a staging tree must not
# depend on which PowerShell starts the script.
Get-ChildItem -LiteralPath $out -Recurse -File -Force |
    Where-Object { $_.Extension -in @('.pdb', '.ilk', '.exp', '.lib') } |
    Remove-Item -Force


# A machine-local leftover "Image File Execution Options" page heap for
# omnirepere.exe (GlobalFlag 0x02000000, PageHeapFlags 0x3) inflates RSS about
# 3x and slows every UI operation.  Clearing it needs administrator rights, so
# the staging tree also publishes a second launch name for the *identical*
# bytes: IFEO matches on image name, therefore a hard link (never a copy -- a
# copy can drift out of sync with the primary binary) can be launched
# page-heap-free by the test harness and by manual QA on such a machine.  The
# .pri travels with the exe under the same name because unpackaged WinUI
# resolves its resource index from `<ExeName>.pri`.
#
# Hard links have no portable managed API across PowerShell hosts (5.1 runs on
# .NET Framework, which has no File::CreateHardLink), so staging declares the
# kernel32 entry point once and fails loudly on a Win32 error.  No
# -UsingNamespace (5.1 already emits it) and resolves the type through
# -PassThru because Add-Type puts it in a generated namespace.
$nativeLink = 'PsNativeLink' -as [type]
if (-not $nativeLink) {
    $nativeLink = Add-Type -Name PsNativeLink -MemberDefinition @"
[DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
public static extern bool CreateHardLink(string fileName, string existingFileName, IntPtr securityAttributes);
"@ -PassThru
}

for ($i = 0; $i -lt $aliasNames.Length; $i++) {
    $link = Join-Path $out $aliasNames[$i]
    $primary = Join-Path $out $aliasPrimaries[$i]
    if (-not (Test-Path -LiteralPath $primary -PathType Leaf)) {
        throw ('cannot hard link staging alias, primary missing: ' + $primary)
    }
    if (Test-Path -LiteralPath $link -PathType Leaf) {
        # The pre-clean leaves a live alias in place, so re-derive it here:
        # keeping it is only honest when it already carries the exact bytes of
        # the freshly staged primary, otherwise it is replaced or the build
        # stops rather than ship a GUI alias pointing at previous code.
        if (Test-StagingPayloadIdentical -Path $link -Source $primary) { continue }
        Remove-Item -LiteralPath $link -Force
    }
    if (-not $nativeLink::CreateHardLink($link, $primary, [IntPtr]::Zero)) {
        throw ('failed to create staging alias ' + $link + ' (Win32 error ' +
            [System.Runtime.InteropServices.Marshal]::GetLastWin32Error() + ')')
    }
}
$modelsLink = Join-Path $out 'models'
$runtimeLink = Join-Path $out 'runtime'
$retiredModels = @('vlm\Qwen3.5-0.8B-Q8_0.gguf')
if ($PreserveStagedAssets) {
    # Assets already live in the staged tree; nothing to copy or link.  The
    # retired Q8 arm is still stripped so a green install never ships it.
    foreach ($retired in $retiredModels) {
        $dead = Join-Path $modelsLink $retired
        if (Test-Path -LiteralPath $dead) {
            Remove-Item -LiteralPath $dead -Force
        }
    }
}
elseif ($SelfContained) {
    Copy-Item -LiteralPath $modelsSource -Destination $modelsLink -Recurse -Force
    Copy-Item -LiteralPath $runtimeSource -Destination $runtimeLink -Recurse -Force
    # RETIRED quant (user verdict 2026-11-25): Q4_K_M is the only shipped VLM weight,
    # so the 774 MB Q8_0 gguf must not ride along in a green install.  The model store
    # keeps it only as an ADR-MODEL-005 bench arm, which is why the cleanup is scoped to
    # the staged copy and never touches the junction (dev) mode.
    foreach ($retired in $retiredModels) {
        $dead = Join-Path $modelsLink $retired
        if (Test-Path -LiteralPath $dead) {
            Remove-Item -LiteralPath $dead -Force
        }
    }
}
else {
    New-Item -ItemType Junction -Path $modelsLink -Target $modelsSource | Out-Null
    New-Item -ItemType Junction -Path $runtimeLink -Target $runtimeSource | Out-Null
}

# CLIP ships as a split export: text_tower.onnx emits last_hidden_state and
# the 512x768 Dense head lives in text_dense.safetensors.  A retired baked
# export kept the same filename but a single `text_embeds` output, so a
# stale store silently degrades query embedding.  Verify the staged store
# against MODEL_BOM.json before anything is launched from it.
$bomPath = Join-Path $repo 'MODEL_BOM.json'
$clipStaged = Join-Path $modelsLink 'clip'
if ((Test-Path -LiteralPath $clipStaged -PathType Container) -and
    (Test-Path -LiteralPath $bomPath -PathType Leaf)) {
    $bom = Get-Content -LiteralPath $bomPath -Raw | ConvertFrom-Json
    $expected = [ordered]@{}
    foreach ($entry in $bom.entries) {
        $shaProp = $entry.PSObject.Properties['sha256']
        if (-not $shaProp) { continue }
        foreach ($file in @('text_tower.onnx', 'text_dense.safetensors', 'vision_tower.onnx')) {
            $fileProp = $shaProp.Value.PSObject.Properties[$file]
            if ($fileProp) { $expected[$file] = [string]$fileProp.Value }
        }
    }
    foreach ($file in $expected.Keys) {
        $artifact = Join-Path $clipStaged $file
        if (-not (Test-Path -LiteralPath $artifact -PathType Leaf)) {
            throw ("CLIP store is missing $file under $clipStaged; delete that directory and download the clip artifacts again from the model panel")
        }
        $actual = (Get-FileHash -LiteralPath $artifact -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected[$file]) {
            throw ("CLIP store has a stale $file (sha256 $actual); delete $clipStaged and download the clip artifacts again from the model panel")
        }
    }
    Write-Host '[staging] CLIP split artifacts match MODEL_BOM.json'
}

# Debug and Release binaries must never share one index/data store: a schema
# change between builds would make the other staging tree unreadable and would
# mix benchmark numbers.  Each staged configuration owns `data` inside its own
# application directory, which is what a green install looks like: index,
# databases, previews and logs all travel with the binaries.
$dataDir = Join-Path $out 'data'
$config = @"
# Staging config generated by tools/gui-verify/Stage.ps1.
# Regenerable: this whole tree lives under _tmp and may be deleted.
[ipc]
endpoint_name = "personal-searchd-staging"

[data]
data_dir = "data"

[index]
$(if ($AdvancedAnalysis) { 'l2 = true' } else { 'l2 = false' })
$(if ($AdvancedAnalysis) { 'l2_clip = true' } else { 'l2_clip = false' })
$(if ($AdvancedAnalysis) { 'video_frames = true' } else { 'video_frames = false' })
$(if ($AdvancedAnalysis) { 'video_asr_seconds = 600' } else { 'video_asr_seconds = 0' })
$(if ($AdvancedAnalysis) { 'concepts = true' } else { 'concepts = false' })
watch = "$Watch"
poll_interval_secs = 300

# Pinned so a UAT run is judged against one fixed retrieval threshold and a
# later change to the compiled-in default cannot silently move the goalposts.
# 0.60 is the multilingual-e5-small provisional floor: e5 cosine scores sit on
# a different distribution than BGE-zh, so the old 0.55 was re-standardised in
# the same change that switched the text embedding model (ADR-MODEL-006).
[search]
vector_min_similarity = 0.60
clip_min_similarity = 0.3
"@
[System.IO.File]::WriteAllText(
    (Join-Path $out 'config.toml'),
    $config,
    [System.Text.UTF8Encoding]::new($false))

# Single source of truth for the staged environment.  Paths are deliberately
# omitted: the GUI clears inherited path variables, and both the supervisor and
# the Rust artifact resolvers default to siblings of the executable
# (`personal-searchd.exe`, `config.toml`, `models/`, `runtime/sherpa/`).  Keeping
# absolute paths here would pin a copied staging tree back to the machine and
# directory that generated it.
$envEntries = [ordered]@{
    PS_GUI_ENDPOINT = '\\.\pipe\personal-searchd-staging'
    PS_INDEXD_ENDPOINT = 'personal-indexd-staging'
}

$envLines = New-Object 'System.Collections.Generic.List[string]'
$envLines.Add('# Staging environment generated by tools/gui-verify/Stage.ps1.')
foreach ($key in $envEntries.Keys) {
    $envLines.Add(('{0}={1}' -f $key, $envEntries[$key]))
}
[System.IO.File]::WriteAllText(
    (Join-Path $out 'staging.env'),
    (($envLines -join "`r`n") + "`r`n"),
    [System.Text.UTF8Encoding]::new($false))

$scriptLines = New-Object 'System.Collections.Generic.List[string]'
$scriptLines.Add('# Dot-source this to reproduce the staging daemon environment in a shell.')
$scriptLines.Add('# Paths are resolved from this file''s directory so the staged tree is relocatable.')
foreach ($key in $envEntries.Keys) {
    $value = [string]$envEntries[$key]
    $scriptLines.Add(('$env:{0} = ''{1}''' -f $key, ($value -replace '''', '''''')))
}
$scriptLines.Add('$env:PS_MODEL_DIR = (Join-Path $PSScriptRoot ''models'')')
$scriptLines.Add('$env:PS_OCR_MODEL_DIR = (Join-Path $PSScriptRoot ''models\ppocr'')')
$scriptLines.Add('$env:PS_L1_MODEL_DIR = (Join-Path $PSScriptRoot ''models\picodet'')')
$scriptLines.Add('$env:PS_CLIP_MODEL_DIR = (Join-Path $PSScriptRoot ''models\clip'')')
$scriptLines.Add('$env:PS_L2_MODEL_DIR = (Join-Path $PSScriptRoot ''models\vlm'')')
$scriptLines.Add('$env:PS_ASR_DOLPHIN_DIR = (Join-Path $PSScriptRoot ''models\dolphin'')')
$scriptLines.Add('$env:SHERPA_ONNX_DLL_DIR = (Join-Path $PSScriptRoot ''runtime\sherpa'')')
$scriptLines.Add('$env:PS_DAEMON_EXE = (Join-Path $PSScriptRoot ''personal-searchd.exe'')')
$scriptLines.Add('$env:PS_DAEMON_CONFIG = (Join-Path $PSScriptRoot ''config.toml'')')
[System.IO.File]::WriteAllText(
    (Join-Path $out 'staging-env.ps1'),
    (($scriptLines -join "`r`n") + "`r`n"),
    [System.Text.UTF8Encoding]::new($false))

New-Item -ItemType Directory -Force -Path $dataDir | Out-Null

# Manifest covers files physically stored in staging.  Junctions are recorded
# as links and never traversed, so the manifest stays bounded and cannot hash
# or count the shared model/runtime stores.
function Get-StagingRegularFiles {
    param([Parameter(Mandatory)][string]$Root)
    $result = New-Object 'System.Collections.Generic.List[object]'
    $stack = New-Object 'System.Collections.Generic.Stack[string]'
    $stack.Push($Root)
    while ($stack.Count -gt 0) {
        $dir = $stack.Pop()
        foreach ($child in Get-ChildItem -LiteralPath $dir -Force) {
            if ($child.Attributes -band [System.IO.FileAttributes]::ReparsePoint) { continue }
            if ($child.PSIsContainer) {
                $stack.Push($child.FullName)
            }
            else {
                $result.Add($child)
            }
        }
    }
    return $result
}

# The manifest describes the application payload only.  `data` is the live
# index, `models`/`runtime` are multi-gigabyte asset stores, and `tpa` is the
# operator's private FFmpeg drop folder, so hashing them would make one
# staging run cost minutes and produce a manifest that is not a release
# artifact.  Each asset directory is recorded separately below.
$manifestRoots = Get-ChildItem -LiteralPath $out -Force |
    Where-Object { $_.Name -notin @('data', 'models', 'runtime', 'tpa') -and
        -not ($_.Attributes -band [System.IO.FileAttributes]::ReparsePoint) }
$files = @($manifestRoots | ForEach-Object {
    if ($_.PSIsContainer) { Get-StagingRegularFiles -Root $_.FullName } else { $_ }
}) |
    Sort-Object FullName |
    ForEach-Object {
        [pscustomobject][ordered]@{
            path = $_.FullName.Substring($out.Length + 1)
            bytes = $_.Length
            sha256 = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
        }
    }
$links = if ($SelfContained -or $PreserveStagedAssets) {
    @()
}
else {
    @(
        [ordered]@{ path = 'models'; target = $modelsSource },
        [ordered]@{ path = 'runtime'; target = $runtimeSource }
    )
}
$manifest = [ordered]@{
    tag = $Tag
    configuration = $Configuration
    self_contained = [bool]($SelfContained -or $PreserveStagedAssets)
    built_at = (Get-Date).ToUniversalTime().ToString('o')
    commit = (& git -C $repo rev-parse HEAD)
    dirty = ((& git -C $repo status --porcelain | Measure-Object).Count -gt 0)
    gui_bin = $GuiBin
    data_dir = $dataDir
    files = $files
    links = $links
}
$manifest | ConvertTo-Json -Depth 5 |
    Set-Content -LiteralPath (Join-Path $out 'manifest.json') -Encoding utf8

$payloadBytes = ($files | Measure-Object -Property bytes -Sum).Sum
[ordered]@{
    staging_root = $out
    configuration = $Configuration
    file_count = $files.Count
    payload_bytes = $payloadBytes
    gui_exe_sha256 = (Get-FileHash -LiteralPath (Join-Path $out 'OmniRepere.exe') -Algorithm SHA256).Hash
    daemon_sha256 = (Get-FileHash -LiteralPath (Join-Path $out 'personal-searchd.exe') -Algorithm SHA256).Hash
    data_dir = $dataDir
    self_contained = [bool]($SelfContained -or $PreserveStagedAssets)
    models_dir = $modelsLink
    runtime_dir = $runtimeLink
} | ConvertTo-Json -Depth 3
