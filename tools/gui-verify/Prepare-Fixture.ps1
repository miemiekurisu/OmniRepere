param([ValidateRange(1000, 100000)][int]$Count = 10000)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$run = Join-Path $repo ('_tmp/tests/gui-native/scenario/' + [guid]::NewGuid().ToString('N'))
$corpus = Join-Path $run 'corpus'
New-Item -ItemType Directory -Force -Path $corpus | Out-Null
# Stable sequence; five disjoint families expose stale rows after query replacement.
$families = @('alpha', 'bravo', 'charlie', '中文文档', '项目资料')
for ($i = 0; $i -lt $Count; $i++) {
    $family = $families[$i % $families.Count]
    $name = '{0}-{1:D6}.txt' -f $family, $i
    [IO.File]::WriteAllText((Join-Path $corpus $name), "file $i $family seed 1380931411", [Text.UTF8Encoding]::new($false))
}
# interprocess turns a namespaced endpoint name into `\\.\pipe\<name>` on Windows, and the launcher
# reads PS_GUI_ENDPOINT verbatim as the pipe path, so the two spellings are recorded apart rather
# than left for each caller to translate (and get wrong in a different way each time).
$endpoint = 'gui-verify-' + [guid]::NewGuid().ToString('N')
$pipeEndpoint = '\\.\pipe\' + $endpoint
$config = Join-Path $run 'config.toml'
$data = (Join-Path $run 'data').Replace('\', '/')
@"
[ipc]
endpoint_name = "$endpoint"
[data]
data_dir = "$data"
[index]
watch = "poll"
poll_interval_secs = 3600
l2 = false
l2_clip = false
video_frames = false
video_asr_seconds = 0
"@ | Set-Content -LiteralPath $config -Encoding utf8
[ordered]@{ config=$config; corpus=$corpus; endpoint=$endpoint; pipe_endpoint=$pipeEndpoint; index_endpoint=($endpoint + '-index'); count=$Count } |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $run 'fixture.json') -Encoding utf8
# Reported the way the corpus and config paths are reported: a mixed-separator path reads as a
# different kind of path than the one it is, and the caller has to guess which.
Write-Output ('FIXTURE=' + (Join-Path $run 'fixture.json'))
