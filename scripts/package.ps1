param(
  [string]$OutDir = 'target\rime-user-package',
  [string]$LmModel = 'data\lm.gram'
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$package = Join-Path $repo $OutDir
$userDir = Join-Path $package 'rime-user'

if (Test-Path $package) {
  Remove-Item -LiteralPath $package -Recurse -Force
}
New-Item -ItemType Directory -Path (Join-Path $userDir 'lua') -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $userDir 'data') -Force | Out-Null

$rustDll = Join-Path $repo 'target\release\coxhup.dll'
$bridgeDll = Join-Path $repo 'target\coxhup_bridge.dll'
$memoryExe = Join-Path $repo 'target\release\user_memory.exe'
if (-not (Test-Path $rustDll)) { throw "missing $rustDll; run cargo build --release" }
if (-not (Test-Path $bridgeDll)) { throw "missing $bridgeDll; build the Lua bridge first" }
if (-not (Test-Path $memoryExe)) { throw "missing $memoryExe; run cargo build --release" }

Copy-Item (Join-Path $repo 'rime-user\default.custom.yaml') $userDir -Force
Copy-Item (Join-Path $repo 'rime-user\weasel.custom.yaml') $userDir -Force
Copy-Item (Join-Path $repo 'rime-user\rime.lua') $userDir -Force
Copy-Item (Join-Path $repo 'rime-integration\tools\Install-RimePackage.ps1') $userDir -Force
Copy-Item (Join-Path $repo 'rime-user\lua\coxhup.lua') (Join-Path $userDir 'lua') -Force
Copy-Item (Join-Path $repo 'rime-integration\schema\coxhup-package.schema.yaml') `
  (Join-Path $userDir 'coxhup.schema.yaml') -Force
Copy-Item $rustDll (Join-Path $userDir 'lua') -Force
Copy-Item $bridgeDll (Join-Path $userDir 'lua') -Force
Copy-Item $memoryExe $userDir -Force

foreach ($name in @('base_table.tsv', 'char_freq.tsv', 'lexicon.bin')) {
  $source = Join-Path $repo (Join-Path 'data' $name)
  if (-not (Test-Path $source)) {
    throw "missing data file $source"
  }
  Copy-Item $source (Join-Path $userDir 'data') -Force
}
$lmSource = Join-Path $repo $LmModel
if (Test-Path $lmSource) {
  Copy-Item $lmSource (Join-Path $userDir 'data\lm.gram') -Force
}

@'
# coxhup Rime package

This directory is a Rime user data directory containing the coxhup schema,
Rust decoder, Lua bridge, data files, and optional octagram language model.

Install:

1. Close Weasel.
2. Point Weasel's RimeUserDir at this directory, or copy its contents into
   %AppData%\Rime (merge default.custom.yaml if you already have one).
3. Run WeaselDeployer.exe /deploy.
4. Select the coxhup schema and type, for example, ni / qrli / yiqinuli.

The schema uses paths relative to this user directory; move the directory as
a whole. `data/lm.gram` is optional; without it, multiword candidates are
hidden and coxhup logs a warning. The included weasel.custom.yaml switches
the candidate window to a horizontal Fluent light skin and enables inline
preedit so input is shown in the target application.

In the candidate window, highlight a coxhup candidate with Tab or the arrow
keys, then press Ctrl+Shift+Delete to delete that candidate's user words and
selection count and refresh the list. Ctrl+Alt+Delete is reserved by Windows.

The package also contains `user_memory.exe` for inspecting or repairing the
Rust user memory:

  user_memory.exe user_memory.tsv list
  user_memory.exe user_memory.tsv remove-count <text>
  user_memory.exe user_memory.tsv remove-word <text>
  user_memory.exe user_memory.tsv reset

Stop WeaselServer before modifying memory from the command line.

Install with:

  .\Install-RimePackage.ps1 -RimeUserDir "$env:APPDATA\Rime"

The installer backs up conflicting default/weasel customization files.
'@ | Set-Content (Join-Path $userDir 'README.md') -Encoding UTF8

$zip = Join-Path $package 'rime-user.zip'
if (Test-Path $zip) { Remove-Item -LiteralPath $zip -Force }
Compress-Archive -Path (Join-Path $userDir '*') -DestinationPath $zip -Force

Write-Output "package ready: $userDir"
Write-Output "zip: $zip"
