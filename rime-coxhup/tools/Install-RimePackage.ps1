param(
  [string]$RimeUserDir = (Join-Path $env:APPDATA 'Rime'),
  [switch]$Force
)

$ErrorActionPreference = 'Stop'
$source = $PSScriptRoot
if (-not (Test-Path (Join-Path $source 'coxhup.schema.yaml'))) {
  throw "Install-RimePackage.ps1 must be run from the packaged coxhup-rime directory"
}
if (-not (Test-Path $RimeUserDir)) {
  New-Item -ItemType Directory -Path $RimeUserDir -Force | Out-Null
}
$conflicts = @('default.custom.yaml', 'weasel.custom.yaml') |
  Where-Object { Test-Path (Join-Path $RimeUserDir $_) }
if ($conflicts -and -not $Force) {
  throw "target already has $($conflicts -join ', '); rerun with -Force after backing it up or merge manually"
}
if ($conflicts) {
  $backup = Join-Path $RimeUserDir ("coxhup-backup-" + (Get-Date -Format 'yyyyMMdd-HHmmss'))
  New-Item -ItemType Directory -Path $backup -Force | Out-Null
  foreach ($name in $conflicts) {
    Copy-Item (Join-Path $RimeUserDir $name) (Join-Path $backup $name) -Force
  }
  Write-Output "backup: $backup"
}
Get-ChildItem -LiteralPath $source -Force | Copy-Item -Destination $RimeUserDir -Recurse -Force
Write-Output "installed to: $RimeUserDir"
Write-Output "run WeaselDeployer.exe /deploy after closing Weasel"
