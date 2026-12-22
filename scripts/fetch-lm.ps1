param(
  [string]$Out = 'data\lm.gram',
  [string]$Model = 'models/essay/zh-hans-t-essay-bgw.gram'
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$target = Join-Path $repo $Out
$url = "https://media.githubusercontent.com/media/rimeinn/octagram-data/master/$Model"

New-Item -ItemType Directory -Path (Split-Path $target) -Force | Out-Null
$python = @"
import pathlib, urllib.request
pathlib.Path(r'''$target''').write_bytes(urllib.request.urlopen(r'''$url''', timeout=180).read())
"@
$python | python -
if (-not (Test-Path $target)) {
  throw "failed to download octagram model"
}
Write-Output "downloaded: $target"
