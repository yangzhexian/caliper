; Caliper Bilingual Windows Installer (English / Simplified Chinese)
; Modern UI 2 (MUI2), per-user install (no forced UAC), preserves user data by default on uninstall.

Unicode True
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "WinMessages.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "nsDialogs.nsh"

!ifndef APP_NAME
  !define APP_NAME "Caliper"
!endif
!ifndef APP_PUBLISHER
  !define APP_PUBLISHER "Caliper Contributors"
!endif
!ifndef APP_VERSION
  !define APP_VERSION "0.1.0"
!endif
!ifndef APP_VERSION_QUAD
  !define APP_VERSION_QUAD "0.1.0.0"
!endif
!ifndef REPO_ROOT
  !define REPO_ROOT "..\.."
!endif
!ifndef STAGING_DIR
  !define STAGING_DIR "${REPO_ROOT}\dist\staging\Caliper-${APP_VERSION}-windows-x86_64"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "${REPO_ROOT}\dist\Caliper-${APP_VERSION}-windows-x86_64-setup.exe"
!endif

!define UNINST_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Caliper"
!define APP_REG_KEY "Software\Caliper"
!ifndef HWND_BROADCAST
  !define HWND_BROADCAST 0xffff
!endif
!ifndef WM_SETTINGCHANGE
  !define WM_SETTINGCHANGE 0x001A
!endif

; General installer metadata
Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\Caliper"
InstallDirRegKey HKCU "${UNINST_REG_KEY}" "InstallLocation"
RequestExecutionLevel user
ManifestDPIAware true
ShowInstDetails show
ShowUninstDetails show

; Installer PE version info
VIProductVersion "${APP_VERSION_QUAD}"
VIAddVersionKey /LANG=1033 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=1033 "FileDescription" "${APP_NAME} Windows Installer"
VIAddVersionKey /LANG=1033 "FileVersion" "${APP_VERSION_QUAD}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=1033 "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "Copyright (c) 2026 ${APP_PUBLISHER} (MIT OR Apache-2.0)"

; Modern UI 2 settings
!define MUI_ABORTWARNING
!define MUI_ICON "${REPO_ROOT}\apps\caliper-desktop\assets\caliper.ico"
!define MUI_UNICON "${REPO_ROOT}\apps\caliper-desktop\assets\caliper.ico"

!define MUI_LANGDLL_REGISTRY_ROOT "HKCU"
!define MUI_LANGDLL_REGISTRY_KEY "${APP_REG_KEY}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "InstallerLanguage"

!define MUI_LICENSEPAGE_TEXT_TOP "$(STR_LICENSE_TOP)"
!define MUI_FINISHPAGE_RUN "$INSTDIR\caliper-desktop.exe"
!define MUI_FINISHPAGE_RUN_TEXT "$(STR_FINISH_LAUNCH)"

; Installer pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${STAGING_DIR}\LICENSE-MIT"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; Uninstaller pages
!insertmacro MUI_UNPAGE_CONFIRM
UninstPage custom un.DataOptionsCreate un.DataOptionsLeave
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

; Supported languages (English + Simplified Chinese)
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_RESERVEFILE_LANGDLL

; Localized UI strings
LangString STR_X64_REQUIRED ${LANG_ENGLISH} "Caliper requires 64-bit Windows (x86_64)."
LangString STR_X64_REQUIRED ${LANG_SIMPCHINESE} "Caliper 仅支持 64 位 Windows (x86_64) 系统。"

LangString STR_LICENSE_TOP ${LANG_ENGLISH} "Caliper is dual-licensed under MIT OR Apache-2.0. Full licenses and third-party notices (including PawnIO.Modules LGPL-2.1-or-later) are installed with the application."
LangString STR_LICENSE_TOP ${LANG_SIMPCHINESE} "Caliper 采用 MIT OR Apache-2.0 双许可发布。完整许可文本与第三方归属声明（含 PawnIO.Modules LGPL-2.1-or-later）将随程序一并安装。"

LangString STR_SEC_CORE ${LANG_ENGLISH} "Caliper Application & CLI (Required)"
LangString STR_SEC_CORE ${LANG_SIMPCHINESE} "Caliper 桌面端与 CLI 核心程序（必选）"

LangString STR_SEC_CORE_DESC ${LANG_ENGLISH} "Installs caliper-desktop.exe, caliper-cli.exe, Start Menu shortcuts, licenses, and uninstaller."
LangString STR_SEC_CORE_DESC ${LANG_SIMPCHINESE} "安装 caliper-desktop.exe、caliper-cli.exe、开始菜单快捷方式、许可声明及卸载程序。"

LangString STR_SEC_DESKTOP ${LANG_ENGLISH} "Create Desktop Shortcut"
LangString STR_SEC_DESKTOP ${LANG_SIMPCHINESE} "创建桌面快捷方式"

LangString STR_SEC_DESKTOP_DESC ${LANG_ENGLISH} "Creates a shortcut to Caliper on your Desktop."
LangString STR_SEC_DESKTOP_DESC ${LANG_SIMPCHINESE} "在桌面创建 Caliper 快捷方式。"

LangString STR_SEC_PATH ${LANG_ENGLISH} "Add Caliper to User PATH (for caliper-cli)"
LangString STR_SEC_PATH ${LANG_SIMPCHINESE} "将安装目录加入用户 PATH（便于直接使用 caliper-cli）"

LangString STR_SEC_PATH_DESC ${LANG_ENGLISH} "Appends the installation directory to your per-user PATH environment variable so caliper-cli can be invoked from any terminal."
LangString STR_SEC_PATH_DESC ${LANG_SIMPCHINESE} "将安装目录添加到当前用户的 PATH 环境变量，方便在任意终端直接运行 caliper-cli 命令。"

LangString STR_SHORTCUT_UNINSTALL ${LANG_ENGLISH} "Uninstall Caliper"
LangString STR_SHORTCUT_UNINSTALL ${LANG_SIMPCHINESE} "卸载 Caliper"

LangString STR_FINISH_LAUNCH ${LANG_ENGLISH} "Launch Caliper"
LangString STR_FINISH_LAUNCH ${LANG_SIMPCHINESE} "立即启动 Caliper"

LangString STR_PATH_TOO_LONG ${LANG_ENGLISH} "Skipped updating user PATH because the existing PATH value is too long for safe modification."
LangString STR_PATH_TOO_LONG ${LANG_SIMPCHINESE} "检测到现有用户 PATH 过长，为避免截断已自动跳过 PATH 修改。"

LangString STR_UN_DATA_TITLE ${LANG_ENGLISH} "User Data Options"
LangString STR_UN_DATA_TITLE ${LANG_SIMPCHINESE} "用户数据保留选项"

LangString STR_UN_DATA_SUBTITLE ${LANG_ENGLISH} "Choose whether to keep your historical benchmark batches and settings."
LangString STR_UN_DATA_SUBTITLE ${LANG_SIMPCHINESE} "选择卸载时是否保留您的历史基准测试批次与配置数据。"

LangString STR_UN_DATA_DESC ${LANG_ENGLISH} "By default, uninstalling Caliper keeps your historical benchmark batches, custom presets, and configuration files (in the portable data folder and %LOCALAPPDATA%\dev.caliper.bench) so they remain intact when upgrading or reinstalling."
LangString STR_UN_DATA_DESC ${LANG_SIMPCHINESE} "默认情况下，卸载 Caliper 会保留您的历史基准测试批次、自定义套装与个人配置数据（位于程序 data 目录及 %LOCALAPPDATA%\dev.caliper.bench），以便日后重装或升级时继续使用。"

LangString STR_UN_DATA_CHECKBOX ${LANG_ENGLISH} "Also permanently delete user benchmark history, custom presets, and settings"
LangString STR_UN_DATA_CHECKBOX ${LANG_SIMPCHINESE} "同时永久删除历史基准测试批次、自定义套装与个人配置数据"

; Variables for custom uninstaller page
Var UnRemoveDataDialog
Var UnRemoveDataCheckbox
Var UnRemoveDataFlag

; ---------------------------------------------------------------------------
; Helper functions: Safe per-user HKCU\Environment\Path management
; ---------------------------------------------------------------------------

; Checks whether haystack ($R0) contains needle ($R1) as a semicolon-delimited entry
; (case-insensitive). Returns "1" in $R2 if found, "0" otherwise.
Function PathContainsEntry
  Push $R3
  Push $R4
  Push $R5
  Push $R6
  StrCpy $R2 "0"

  ; Strip trailing backslash from needle for normalized comparison
  StrCpy $R6 $R1
  StrCpy $R5 $R6 1 -1
  ${If} $R5 == "\"
    StrCpy $R6 $R6 -1
  ${EndIf}

  StrCpy $R3 "$R0;"
  ${DoWhile} $R3 != ""
    ; Find next semicolon
    StrCpy $R4 0
    ${Do}
      StrCpy $R5 $R3 1 $R4
      ${If} $R5 == ""
      ${OrIf} $R5 == ";"
        ${ExitDo}
      ${EndIf}
      IntOp $R4 $R4 + 1
    ${Loop}

    ${If} $R4 == 0
      StrCpy $R5 ""
    ${Else}
      StrCpy $R5 $R3 $R4
    ${EndIf}
    IntOp $R4 $R4 + 1
    StrCpy $R3 $R3 "" $R4

    ; Strip trailing backslash from segment
    ${If} $R5 != ""
      Push $R5
      StrCpy $R5 $R5 1 -1
      ${If} $R5 == "\"
        Pop $R5
        StrCpy $R5 $R5 -1
      ${Else}
        Pop $R5
      ${EndIf}
      ${If} $R5 == $R6
        StrCpy $R2 "1"
        ${ExitDo}
      ${EndIf}
    ${EndIf}
  ${Loop}

  Pop $R6
  Pop $R5
  Pop $R4
  Pop $R3
FunctionEnd

Function AddInstDirToUserPath
  Push $0
  Push $1
  Push $2
  Push $R0
  Push $R1
  Push $R2

  ; Query byte length of HKCU\Environment\Path without expanding variables
  ; HKEY_CURRENT_USER = 0x80000001, RRF_RT_REG_SZ|RRF_RT_REG_EXPAND_SZ|RRF_NOEXPAND = 0x10000006
  System::Call 'advapi32::RegGetValueW(p 0x80000001, w "Environment", w "Path", i 0x10000006, *i .r1, p 0, *i .r2) i .r0'

  ${If} $0 == 2
    ; ERROR_FILE_NOT_FOUND -> create user Path
    WriteRegExpandStr HKCU "Environment" "Path" "$INSTDIR"
    WriteRegStr HKCU "${APP_REG_KEY}" "AddedToUserPath" "1"
    SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=5000
  ${ElseIf} $0 == 0
    ; Guard against NSIS_MAX_STRLEN truncation (default 1024 WCHARs = 2048 bytes)
    ${If} $2 >= 1600
      DetailPrint "$(STR_PATH_TOO_LONG)"
    ${Else}
      ReadRegStr $R0 HKCU "Environment" "Path"
      StrCpy $R1 "$INSTDIR"
      Call PathContainsEntry
      ${If} $R2 != "1"
        ${If} $R0 == ""
          StrCpy $R0 "$INSTDIR"
        ${Else}
          StrCpy $1 $R0 1 -1
          ${If} $1 == ";"
            StrCpy $R0 "$R0$INSTDIR"
          ${Else}
            StrCpy $R0 "$R0;$INSTDIR"
          ${EndIf}
        ${EndIf}
        WriteRegExpandStr HKCU "Environment" "Path" "$R0"
        WriteRegStr HKCU "${APP_REG_KEY}" "AddedToUserPath" "1"
        SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=5000
      ${EndIf}
    ${EndIf}
  ${EndIf}

  Pop $R2
  Pop $R1
  Pop $R0
  Pop $2
  Pop $1
  Pop $0
FunctionEnd

Function un.RemoveInstDirFromUserPath
  Push $0
  Push $1
  Push $2
  Push $R0
  Push $R1
  Push $R2
  Push $R3
  Push $R4
  Push $R5
  Push $R6

  ReadRegStr $0 HKCU "${APP_REG_KEY}" "AddedToUserPath"
  ${If} $0 != "1"
    Goto done
  ${EndIf}

  System::Call 'advapi32::RegGetValueW(p 0x80000001, w "Environment", w "Path", i 0x10000006, *i .r1, p 0, *i .r2) i .r0'
  ${If} $0 != 0
  ${OrIf} $2 >= 1900
    Goto done
  ${EndIf}

  ReadRegStr $R0 HKCU "Environment" "Path"
  StrCpy $R6 "$INSTDIR"
  StrCpy $R5 $R6 1 -1
  ${If} $R5 == "\"
    StrCpy $R6 $R6 -1
  ${EndIf}

  StrCpy $R1 ""
  StrCpy $R3 "$R0;"
  ${DoWhile} $R3 != ""
    StrCpy $R4 0
    ${Do}
      StrCpy $R5 $R3 1 $R4
      ${If} $R5 == ""
      ${OrIf} $R5 == ";"
        ${ExitDo}
      ${EndIf}
      IntOp $R4 $R4 + 1
    ${Loop}

    ${If} $R4 == 0
      StrCpy $R2 ""
    ${Else}
      StrCpy $R2 $R3 $R4
    ${EndIf}
    IntOp $R4 $R4 + 1
    StrCpy $R3 $R3 "" $R4

    ${If} $R2 != ""
      StrCpy $R5 $R2
      StrCpy $1 $R5 1 -1
      ${If} $1 == "\"
        StrCpy $R5 $R5 -1
      ${EndIf}
      ${If} $R5 != $R6
        ${If} $R1 == ""
          StrCpy $R1 "$R2"
        ${Else}
          StrCpy $R1 "$R1;$R2"
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${Loop}

  ${If} $R1 == ""
    DeleteRegValue HKCU "Environment" "Path"
  ${Else}
    WriteRegExpandStr HKCU "Environment" "Path" "$R1"
  ${EndIf}
  SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=5000

done:
  Pop $R6
  Pop $R5
  Pop $R4
  Pop $R3
  Pop $R2
  Pop $R1
  Pop $R0
  Pop $2
  Pop $1
  Pop $0
FunctionEnd

; ---------------------------------------------------------------------------
; Installer initialization & sections
; ---------------------------------------------------------------------------

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "$(STR_X64_REQUIRED)"
    Abort
  ${EndIf}
  !insertmacro MUI_LANGDLL_DISPLAY
FunctionEnd

Section "$(STR_SEC_CORE)" SecCore
  SectionIn RO

  SetOutPath "$INSTDIR"
  File "${STAGING_DIR}\caliper-desktop.exe"
  File "${STAGING_DIR}\caliper-cli.exe"
  File "${STAGING_DIR}\README.txt"
  File "${STAGING_DIR}\LICENSE-MIT"
  File "${STAGING_DIR}\LICENSE-APACHE"
  File "${STAGING_DIR}\THIRD-PARTY-NOTICES.md"

  SetOutPath "$INSTDIR\licenses"
  File "${STAGING_DIR}\licenses\PawnIO-COPYING"

  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Start Menu shortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\caliper-desktop.exe" "" "$INSTDIR\caliper-desktop.exe" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\$(STR_SHORTCUT_UNINSTALL).lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\Uninstall.exe" 0

  ; Standard Windows "Apps & Features" uninstall registration (per-user HKCU)
  WriteRegStr HKCU "${UNINST_REG_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "DisplayIcon" "$INSTDIR\caliper-desktop.exe,0"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_REG_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_REG_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_REG_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_REG_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINST_REG_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "$(STR_SEC_DESKTOP)" SecDesktop
  SetOutPath "$INSTDIR"
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\caliper-desktop.exe" "" "$INSTDIR\caliper-desktop.exe" 0
SectionEnd

Section "$(STR_SEC_PATH)" SecPath
  Call AddInstDirToUserPath
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "$(STR_SEC_CORE_DESC)"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "$(STR_SEC_DESKTOP_DESC)"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecPath} "$(STR_SEC_PATH_DESC)"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---------------------------------------------------------------------------
; Uninstaller initialization, custom data-preservation page & section
; ---------------------------------------------------------------------------

Function un.onInit
  StrCpy $UnRemoveDataFlag ${BST_UNCHECKED}
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

Function un.DataOptionsCreate
  !insertmacro MUI_HEADER_TEXT "$(STR_UN_DATA_TITLE)" "$(STR_UN_DATA_SUBTITLE)"
  nsDialogs::Create 1018
  Pop $UnRemoveDataDialog
  ${If} $UnRemoveDataDialog == error
    Abort
  ${EndIf}

  ${NSD_CreateLabel} 0 0 100% 48u "$(STR_UN_DATA_DESC)"
  Pop $0

  ${NSD_CreateCheckbox} 0 56u 100% 18u "$(STR_UN_DATA_CHECKBOX)"
  Pop $UnRemoveDataCheckbox
  ${NSD_SetState} $UnRemoveDataCheckbox $UnRemoveDataFlag

  nsDialogs::Show
FunctionEnd

Function un.DataOptionsLeave
  ${NSD_GetState} $UnRemoveDataCheckbox $UnRemoveDataFlag
FunctionEnd

Section "Uninstall"
  ; Remove shortcuts
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\$(STR_SHORTCUT_UNINSTALL).lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  ; Clean PATH if installer added it
  Call un.RemoveInstDirFromUserPath

  ; Remove installed binaries and compliance documents
  Delete "$INSTDIR\caliper-desktop.exe"
  Delete "$INSTDIR\caliper-cli.exe"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\LICENSE-MIT"
  Delete "$INSTDIR\LICENSE-APACHE"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.md"
  Delete "$INSTDIR\licenses\PawnIO-COPYING"
  RMDir "$INSTDIR\licenses"
  Delete "$INSTDIR\Uninstall.exe"

  ; Preserve user data by default; remove only when explicitly checked
  ${If} $UnRemoveDataFlag == ${BST_CHECKED}
    RMDir /r "$INSTDIR\data"
    RMDir /r "$LOCALAPPDATA\dev.caliper.bench"
  ${EndIf}

  ; Non-recursive RMDir preserves $INSTDIR\data if kept
  RMDir "$INSTDIR"

  ; Remove uninstall and installer metadata registry keys
  DeleteRegKey HKCU "${UNINST_REG_KEY}"
  DeleteRegKey HKCU "${APP_REG_KEY}"
SectionEnd
