param(
  [switch]$SkipTests,
  [switch]$FetchLm,
  [string]$BridgeDll = ''
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $repo

function Invoke-Checked {
  param(
    [string]$Description,
    [scriptblock]$Action
  )
  Write-Host "==> $Description"
  & $Action
  if ($LASTEXITCODE -ne 0) {
    throw "$Description failed (exit code $LASTEXITCODE)"
  }
}

function Find-BridgeDll {
  $candidates = @()
  if ($BridgeDll) {
    $candidates += $BridgeDll
  }
  $candidates += @(
    (Join-Path $repo 'target\coxhup_bridge.dll'),
    (Join-Path $env:APPDATA 'Rime\lua\coxhup_bridge.dll'),
    (Join-Path $repo 'rime-user\lua\coxhup_bridge.dll')
  )
  foreach ($candidate in $candidates) {
    if ($candidate -and (Test-Path -LiteralPath $candidate)) {
      return (Resolve-Path -LiteralPath $candidate).Path
    }
  }
  return $null
}

$testTemp = Join-Path $repo 'target\test-tmp'
New-Item -ItemType Directory -Path $testTemp -Force | Out-Null

if ($FetchLm) {
  $lm = Join-Path $repo 'data\lm.gram'
  if (-not (Test-Path -LiteralPath $lm)) {
    Invoke-Checked 'download LM model' { & (Join-Path $repo 'scripts\fetch-lm.ps1') }
  }
}

Invoke-Checked 'build Rust release binaries' {
  cargo build --release
}

if (-not $SkipTests) {
  $oldTemp = $env:TEMP
  $oldTmp = $env:TMP
  try {
    $env:TEMP = $testTemp
    $env:TMP = $testTemp
    Invoke-Checked 'run Rust tests' { cargo test --release }
  } finally {
    $env:TEMP = $oldTemp
    $env:TMP = $oldTmp
  }
}

Invoke-Checked 'build compact lexicon' {
  cargo run --release --bin build_lexicon
}

$bridge = Find-BridgeDll
if (-not $bridge) {
  $luaHeaders = Join-Path $repo 'upstream\lua'
  $rimeLuaLib = Join-Path $repo 'target\rime_lua.lib'
  if ((Test-Path -LiteralPath $luaHeaders) -and (Test-Path -LiteralPath $rimeLuaLib)) {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vsPath = ''
    if (Test-Path -LiteralPath $vswhere) {
      $vsPath = (& $vswhere -latest -products * -property installationPath |
        Select-Object -First 1).Trim()
    }
    $vcvars = if ($vsPath) {
      Join-Path $vsPath 'VC\Auxiliary\Build\vcvars64.bat'
    } else {
      ''
    }
    if (-not (Test-Path -LiteralPath $vcvars)) {
      throw '找不到 Lua bridge 编译依赖：需要 vcvars64.bat、upstream/lua 头文件和 target/rime_lua.lib'
    }
    $build = @(
      "call `"$vcvars`" >nul",
      "cl /nologo /std:c++17 /EHsc /utf-8 /LD /I `"$luaHeaders`" /I `"$repo\rime-integration\include`" `"$repo\rime-integration\lua\coxhup_bridge.cc`" /Fe:`"$repo\target\coxhup_bridge.dll`" /link `"$rimeLuaLib`""
    ) -join ' && '
    Invoke-Checked 'build Lua bridge' { cmd /c $build }
    $bridge = Join-Path $repo 'target\coxhup_bridge.dll'
  }
}

if (-not $bridge) {
  throw @'
找不到 coxhup_bridge.dll。
请提供 -BridgeDll <path>，或先按 src/TECHNICAL.md 构建 Lua bridge。
当前仓库已清理 upstream/，不会自动下载 Lua/librime 构建依赖。
'@
}

$targetBridge = Join-Path $repo 'target\coxhup_bridge.dll'
if ((Resolve-Path -LiteralPath $bridge).Path -ne $targetBridge) {
  Write-Host "==> reuse Lua bridge: $bridge"
  Copy-Item -LiteralPath $bridge -Destination $targetBridge -Force
}

Invoke-Checked 'package Rime release' { & (Join-Path $repo 'scripts\package.ps1') }

$package = Join-Path $repo 'target\rime-user-package\rime-user'
$zip = Join-Path $repo 'target\rime-user-package\rime-user.zip'
Write-Host ''
Write-Host "package: $package"
Write-Host "zip:     $zip"
