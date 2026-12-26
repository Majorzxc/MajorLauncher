# Обновление ложится в ту папку, где лаунчер уже стоит, и не оставляет вторую копию.
# Ставит и удаляет лаунчер по-настоящему (папки — временные, ключи реестра — как у
# игрока), поэтому на компьютере с установленным лаунчером не запускается.
#
#   powershell -ExecutionPolicy Bypass -File scripts/check-installer.ps1 <setup.exe>
param([Parameter(Mandatory = $true)][string]$Setup)

$ErrorActionPreference = "Stop"
$Setup = (Resolve-Path $Setup).Path
$current = "HKCU:\Software\Majorzxc\MajorLauncher"
$old = "HKCU:\Software\github\MajorLauncher"
$uninstall = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MajorLauncher"
$default = "$env:LOCALAPPDATA\MajorLauncher"
foreach ($p in $current, $old, $uninstall, $default) {
  if (Test-Path $p) { throw "лаунчер здесь уже установлен ($p) — проверка только для чистой Windows" }
}
$root = Join-Path ([IO.Path]::GetTempPath()) "ml-installer-check"
$shell = New-Object -ComObject WScript.Shell
$link = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\MajorLauncher.lnk"
$failed = @()

function Set-Dir([string]$key, [string]$dir) {
  New-Item $key -Force | Out-Null
  Set-Item $key $dir
}

# Старая копия: вместо программы — файл-пустышка.
function New-Copy([string]$dir) {
  New-Item -ItemType Directory -Force $dir | Out-Null
  Set-Content "$dir\majorlauncher.exe" "old"
  Set-Content "$dir\uninstall.exe" "old"
}

function Test-Real([string]$dir) {
  (Test-Path "$dir\majorlauncher.exe") -and (Get-Item "$dir\majorlauncher.exe").Length -gt 1MB
}

function Clear-All {
  foreach ($k in $current, $old, $uninstall) { if (Test-Path $k) { Remove-Item $k -Recurse -Force } }
  foreach ($k in "HKCU:\Software\Majorzxc", "HKCU:\Software\github") {
    if ((Test-Path $k) -and -not (Get-ChildItem $k)) { Remove-Item $k -Force }
  }
  foreach ($d in $default, $root) { if (Test-Path $d) { Remove-Item $d -Recurse -Force } }
  if (Test-Path $link) { Remove-Item $link -Force }
}

function Invoke-Case([string]$name, [string[]]$flags, [scriptblock]$prepare, [scriptblock]$check) {
  Clear-All
  try {
    & $prepare
    $p = Start-Process $Setup -ArgumentList $flags -PassThru
    if (-not $p.WaitForExit(60000)) { $p.Kill(); throw "установщик не закончил за минуту" }
    if ($p.ExitCode -ne 0) { throw "код выхода $($p.ExitCode)" }
    $problems = @(& $check)
    if ($problems) { throw ($problems -join "; ") }
    Write-Host "  верно: $name"
  } catch {
    Write-Host "  ОШИБКА: $name — $_"
    $script:failed += $name
  } finally {
    Clear-All
  }
}

$own = "$root\Свои игры\MajorLauncher"
try {
  foreach ($mode in "/P", "/S") {
    Invoke-Case "$mode 1.0.0 в своей папке" $mode, "/UPDATE" {
      New-Copy $own; Set-Dir $old $own
    } {
      if (-not (Test-Real $own)) { "новая версия не в прежней папке" }
      if (Test-Path $default) { "появилась вторая копия" }
      if (Test-Path $old) { "остался старый ключ" }
      if ((Get-Item $current).GetValue("") -ne $own) { "папка не записана" }
    }

    Invoke-Case "$mode 1.0.1 уже встал второй копией" $mode, "/UPDATE" {
      New-Copy $own; Set-Dir $old $own
      New-Copy $default; Set-Dir $current $default
      $s = $shell.CreateShortcut($link)
      $s.TargetPath = "$default\majorlauncher.exe"; $s.WorkingDirectory = $default; $s.Save()
    } {
      if (-not (Test-Real $own)) { "новая версия не в прежней папке" }
      if (Test-Path $default) { "вторая копия осталась" }
      # WScript читает ярлык не в Юникоде: на английской Windows (серверы GitHub)
      # «Свои игры» превращаются в «???? ????». Ещё там временная папка записана
      # коротким именем (RUNNER~1). Поэтому сверяем только середину и хвост пути.
      $target = $shell.CreateShortcut($link).TargetPath
      if ($target -notlike "*\ml-installer-check\*\MajorLauncher\majorlauncher.exe") { "ярлык ведёт не туда: «$target»" }
    }

    Invoke-Case "$mode старую папку удалили вручную" $mode, "/UPDATE" {
      Set-Dir $old $own
      New-Copy $default; Set-Dir $current $default
    } {
      if (-not (Test-Real $default)) { "новая версия не там, где лежал лаунчер" }
      if (Test-Path $own) { "папка появилась заново" }
    }

    Invoke-Case "$mode обычная папка" $mode, "/UPDATE" {
      New-Copy $default; Set-Dir $old $default
    } {
      if (-not (Test-Real $default)) { "новая версия не в обычной папке" }
    }
  }

  # Так обновляет лаунчер с 1.0.2: папка названа прямо, даже если реестр о ней не знает.
  Invoke-Case "папка из самого лаунчера" "/P", "/UPDATE", "/D=$own" {
    New-Copy $own
  } {
    if (-not (Test-Real $own)) { "новая версия не в папке лаунчера" }
    if (Test-Path $default) { "появилась вторая копия" }
  }
} finally {
  Clear-All
}
if ($failed) { throw "не прошло: $($failed.Count)" }
Write-Host "Обновление ложится в прежнюю папку."
