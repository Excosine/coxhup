param(
  [switch]$SkipTests,
  [switch]$SkipLexicon,
  [switch]$FetchLm,
  [string]$BridgeDll = ''
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $repo

if ($FetchLm) {
  $lm = Join-Path $repo 'data\lm.gram'
  if (-not (Test-Path -LiteralPath $lm)) {
    & (Join-Path $repo 'scripts\fetch-lm.ps1')
    if ($LASTEXITCODE -ne 0) {
      throw "fetch LM failed (exit code $LASTEXITCODE)"
    }
  }
}

$cargoArgs = @('xtask', 'package')
if ($SkipTests) { $cargoArgs += '--skip-tests' }
if ($SkipLexicon) { $cargoArgs += '--skip-lexicon' }
if ($BridgeDll) {
  $cargoArgs += '--bridge'
  $cargoArgs += $BridgeDll
}

& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) {
  exit $LASTEXITCODE
}
