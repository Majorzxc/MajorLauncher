# Вписать в собранный лаунчер, что он ставится установщиком NSIS.
#
# Обычно это делает `tauri bundle` перед упаковкой. Если exe уже подписан,
# такая правка портит подпись, поэтому отметка ставится до подписи. Увидев её
# на месте, `tauri bundle` файл не меняет.
#
#   pwsh scripts/mark-bundle.ps1 target/release/majorlauncher.exe
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = "Stop"

$path = (Resolve-Path $Exe).Path
$latin = [Text.Encoding]::GetEncoding(28591) # байт = символ
$bytes = [IO.File]::ReadAllBytes($path)
$text = $latin.GetString($bytes)
$from = "__TAURI_BUNDLE_TYPE_VAR_UNK"
$to = "__TAURI_BUNDLE_TYPE_VAR_NSS"

$at = $text.IndexOf($from, [StringComparison]::Ordinal)
if ($at -lt 0) { throw "в $Exe нет отметки $from — её уже заменили или Tauri хранит её иначе" }
if ($text.IndexOf($from, $at + 1, [StringComparison]::Ordinal) -ge 0) { throw "отметок $from несколько — непонятно, какую менять" }

$latin.GetBytes($to).CopyTo($bytes, $at)
[IO.File]::WriteAllBytes($path, $bytes)
"отметка NSIS поставлена"
