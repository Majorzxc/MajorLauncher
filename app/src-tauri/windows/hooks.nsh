; Обновление ложится в ту папку, где лаунчер уже стоит.
;
; Tauri помнит папку установки в Software\<издатель>\MajorLauncher. В 1.0.0
; издатель не был указан, и ключ назывался «github»; в 1.0.1 он стал «Majorzxc».
; Из-за этого 1.0.1 не находил прежнюю папку: у тех, кто выбрал свою, вставал
; второй копией в %LOCALAPPDATA%, а ярлыки открывали старую версию.
;
; Издателя и название в tauri.conf.json больше не менять — или добавить сюда
; прежний ключ. Проверка: scripts/check-installer.ps1.

!include LogicLib.nsh

!define ML_OLD_KEY "Software\github\MajorLauncher"
!define ML_EXE "majorlauncher.exe"

; Прежняя папка, если лаунчер в ней ещё лежит.
Var MlOldDir
; Папка, куда мимо прежней попал 1.0.1.
Var MlStrayDir

!macro ML_USE_OLD_DIR
  ReadRegStr $MlOldDir HKCU "${ML_OLD_KEY}" ""
  ${If} $MlOldDir != ""
    ${If} ${FileExists} "$MlOldDir\${ML_EXE}"
      StrCpy $INSTDIR $MlOldDir
    ${Else}
      StrCpy $MlOldDir ""
    ${EndIf}
  ${EndIf}
!macroend

; До первой страницы: и обновление, и ручная установка сразу показывают
; прежнюю папку. Выбрать другую вручную по-прежнему можно.
!define MUI_CUSTOMFUNCTION_GUIINIT MlGuiInit
Function MlGuiInit
  !insertmacro ML_USE_OLD_DIR
FunctionEnd

; Ярлык на лишнюю копию — на эту. Создаётся заново: у него меняется и папка.
!macro ML_MOVE_SHORTCUT shortcut
  ${If} ${FileExists} "${shortcut}"
    !insertmacro IsShortcutTarget "${shortcut}" "$MlStrayDir\${ML_EXE}"
    Pop $0
    ${If} $0 = 1
      CreateShortcut "${shortcut}" "$INSTDIR\${ML_EXE}"
      !insertmacro SetLnkAppUserModelId "${shortcut}"
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; Без окна страниц нет и MlGuiInit не вызывается.
  ${If} ${Silent}
    StrCpy $MlStrayDir $INSTDIR
    !insertmacro ML_USE_OLD_DIR
    SetOutPath $INSTDIR
    ; Папку по умолчанию установщик уже создал: пустая не нужна.
    ${If} $MlStrayDir != $INSTDIR
      RMDir "$MlStrayDir"
    ${EndIf}
  ${EndIf}
  ; Дальше установщик запишет сюда новую папку — запоминаем, что было.
  ReadRegStr $MlStrayDir HKCU "${MANUPRODUCTKEY}" ""
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Вернулись в прежнюю папку — вторая копия больше не нужна.
  ${If} $MlOldDir != ""
  ${AndIf} $MlOldDir == $INSTDIR
  ${AndIf} $MlStrayDir != ""
  ${AndIf} $MlStrayDir != $INSTDIR
  ${AndIf} ${FileExists} "$MlStrayDir\${ML_EXE}"
    !insertmacro ML_MOVE_SHORTCUT "$DESKTOP\${PRODUCTNAME}.lnk"
    !insertmacro ML_MOVE_SHORTCUT "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    !insertmacro ML_MOVE_SHORTCUT "$APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\${PRODUCTNAME}.lnk"
    Delete "$MlStrayDir\${ML_EXE}"
    Delete "$MlStrayDir\uninstall.exe"
    ; Только пустую: чужие файлы в ней не трогаем.
    RMDir "$MlStrayDir"
  ${EndIf}
  ; Папка теперь записана под нынешним издателем.
  DeleteRegKey HKCU "${ML_OLD_KEY}"
  DeleteRegKey /ifempty HKCU "Software\github"
!macroend
