param(
  [string]$RimeDir = 'C:\Program Files\Rime\weasel-0.18.0',
  [string]$VcVars = '',
  [switch]$KeepUserDir
)

$ErrorActionPreference = 'Stop'

$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$rimeDll = Join-Path $RimeDir 'rime.dll'
$sharedData = Join-Path $RimeDir 'data'
if (-not (Test-Path $rimeDll)) {
  throw "rime.dll not found: $rimeDll"
}
if (-not (Test-Path $sharedData)) {
  throw "Rime shared data not found: $sharedData"
}

if (-not $VcVars) {
  $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
  if (Test-Path $vswhere) {
    $vsPath = (& $vswhere -latest -products * -property installationPath | Select-Object -First 1).Trim()
    if ($vsPath) {
      $VcVars = Join-Path $vsPath 'VC\Auxiliary\Build\vcvars64.bat'
    }
  }
}
if (-not (Test-Path $VcVars)) {
  throw "vcvars64.bat not found; pass -VcVars <path>"
}

$userData = Join-Path $repo 'target\rime-regression-user'
if (Test-Path $userData) {
  Remove-Item -LiteralPath $userData -Recurse -Force
}
New-Item -ItemType Directory -Path $userData | Out-Null
Copy-Item (Join-Path $repo 'coxhup-rime\default.custom.yaml') $userData -Force
Copy-Item (Join-Path $repo 'coxhup-rime\coxhup.schema.yaml') $userData -Force
Copy-Item (Join-Path $repo 'coxhup-rime\rime.lua') $userData -Force
Copy-Item (Join-Path $repo 'coxhup-rime\lua') (Join-Path $userData 'lua') -Recurse -Force

$exe = Join-Path $repo 'target\rime_regression.exe'
$include = Join-Path $repo 'upstream\rime-librime\src'
$source = Join-Path $repo 'rime-coxhup\tools\rime_regression.cc'
$build = "call `"$VcVars`" >nul && cl /nologo /std:c++17 /EHsc /utf-8 /I `"$include`" `"$source`" /Fe:`"$exe`""
Push-Location $repo
try {
  & cmd /c $build
  if ($LASTEXITCODE -ne 0) {
    throw "failed to build Rime regression tool"
  }
  $memory = Join-Path $userData 'user_memory.tsv'
  $oldMemory = $env:COXHUP_USER_MEMORY
  $env:COXHUP_USER_MEMORY = $memory
  try {
    & $exe $rimeDll $sharedData $userData 'coxhup' $memory
    $code = $LASTEXITCODE
  } finally {
    if ($null -eq $oldMemory) {
      Remove-Item Env:COXHUP_USER_MEMORY -ErrorAction SilentlyContinue
    } else {
      $env:COXHUP_USER_MEMORY = $oldMemory
    }
  }
  if ($code -ne 0) {
    exit $code
  }
} finally {
  Pop-Location
  Remove-Item (Join-Path $repo 'rime_regression.obj') -Force -ErrorAction SilentlyContinue
  if (-not $KeepUserDir -and (Test-Path $userData)) {
    Remove-Item -LiteralPath $userData -Recurse -Force
  }
}
