; Compile with scripts/build-installer.ps1. The fixture variant cannot touch
; the real user installation, registry or Start menu.
Target amd64-unicode
Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID zlib
CRCCheck force
Name "flowGo"
OutFile "${OUTPUT}"
Caption "flowGo ${VERSION} · 本地预览"
UninstallCaption "flowGo · 维护"
BrandingText "flowGo  ·  Windows x64"
ShowInstDetails nevershow
ShowUninstDetails nevershow
!define MUI_ICON "${__FILEDIR__}\..\..\crates\flowgo-app\assets\flowgo.ico"
!define MUI_UNICON "${MUI_ICON}"
!include MUI2.nsh
!include LogicLib.nsh
!include nsDialogs.nsh
!include FileFunc.nsh

Var Current
Var Previous
Var CanRollback
Var Action
Var Menu
Var Cache
Var Data
Var Status
Var Retries
Var Dialog

Page custom InstallPage InstallLeave
!insertmacro MUI_PAGE_INSTFILES
UninstPage custom un.Maintenance un.Confirm
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

!macro StopWith Code Text
  IfSilent +2
    MessageBox MB_OK|MB_ICONSTOP "${Text}"
  SetErrorLevel ${Code}
  Quit
!macroend

!macro CheckResult
  ${If} $Status == 10
    !insertmacro StopWith 10 "flowGo 正在运行。请先从托盘退出，再重试。"
  ${ElseIf} $Status == 11
    !insertmacro StopWith 11 "文件校验失败或版本已变化。请检查安装包、备份及安装目录后重试。"
  ${ElseIf} $Status == 12
    !insertmacro StopWith 12 "当前配置来自更高版本。请使用与之兼容的版本。"
  ${ElseIf} $Status == 13
    !insertmacro StopWith 13 "请用普通用户运行，检查目录权限、链接及文件占用。"
  ${ElseIf} $Status == 15
    !insertmacro StopWith 15 "更新清单、签名或安装文件校验未通过，已阻止更换版本。"
  ${ElseIf} $Status == 16
    IfSilent +2
      MessageBox MB_OK|MB_ICONEXCLAMATION "程序文件已处理，开始菜单快捷方式未更改。"
    SetErrorLevel 16
  ${ElseIf} $Status == 17
    !insertmacro StopWith 17 "已有相同或更高版本。需要回退时，请使用已安装版本的维护入口。"
  ${ElseIf} $Status != 0
    !insertmacro StopWith 14 "无法完成维护。请检查剩余空间、目录权限和文件占用，再重新运行安装包。"
  ${EndIf}
!macroend

!ifdef TESTROOT
  !define MODE_PREFIX "fixture-"
!else
  !define MODE_PREFIX ""
!endif

!macro InvokeHelper Mode
  ClearErrors
  ExecWait '"$PLUGINSDIR\flowgo-maintenance.exe" ${MODE_PREFIX}${Mode} ${VERSION} "$EXEPATH"' $Status
  IfErrors 0 +2
    StrCpy $Status 14
  !insertmacro CheckResult
!macroend

!macro Init
  SetShellVarContext current
  !ifdef TESTROOT
    StrCpy $INSTDIR "${TESTROOT}\Local\Programs\flowGo"
  !else
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\flowGo"
    IfSilent 0 +3
      SetErrorLevel 13
      Quit
  !endif
  InitPluginsDir
  File "/oname=$PLUGINSDIR\flowgo-maintenance.exe" "${HELPER}"
  wait_for_preview:
  ClearErrors
  ExecWait '"$PLUGINSDIR\flowgo-maintenance.exe" ${MODE_PREFIX}preview ${VERSION} "$EXEPATH"' $Status
  IfErrors 0 +2
    StrCpy $Status 14
  ${If} $Status == 10
  ${AndIf} $Retries > 0
    IntOp $Retries $Retries - 1
    Sleep 200
    Goto wait_for_preview
  ${EndIf}
  !insertmacro CheckResult
  ReadINIStr $Current "$PLUGINSDIR\summary.ini" versions current
  ReadINIStr $Previous "$PLUGINSDIR\summary.ini" versions previous
  ReadINIStr $CanRollback "$PLUGINSDIR\summary.ini" versions rollback
!macroend

!macro Button Text
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:${Text}"
!macroend

Function .onInit
  StrCpy $Retries 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/FROMFLOWGO" $1
  ${IfNot} ${Errors}
    StrCpy $Retries 30
  ${EndIf}
  !insertmacro Init
  StrCpy $Action install
  ${If} $Current == ""
    StrCpy $Action install-menu
  ${EndIf}
FunctionEnd

Function InstallPage
  nsDialogs::Create 1018
  Pop $Dialog
  ${If} $Dialog == error
    !insertmacro StopWith 14 "无法打开安装向导。"
  ${EndIf}
  ${If} $Current == ""
    !insertmacro MUI_HEADER_TEXT "安装 flowGo" "仅为当前用户安装，无需管理员权限。"
    ${NSD_CreateLabel} 0 4u 100% 12u "安装位置"
    Pop $0
    ${NSD_CreateLabel} 0 20u 100% 30u "$INSTDIR"
    Pop $0
    ${NSD_CreateCheckbox} 0 54u 100% 14u "在开始菜单创建快捷方式"
    Pop $Menu
    ${NSD_Check} $Menu
    ${NSD_CreateLabel} 0 79u 100% 28u "新配置默认索引本机固定磁盘，可在设置中关闭。开机启动和 MCP 默认关闭。"
    Pop $0
    ${NSD_CreateLabel} 0 115u 100% 22u "版本 ${VERSION} · 未签名的本地预览，仅供本机验证。"
    Pop $0
    !insertmacro Button "安装"
  ${Else}
    !insertmacro MUI_HEADER_TEXT "升级 flowGo" "$Current  →  ${VERSION}"
    ${NSD_CreateLabel} 0 5u 100% 30u "本次变更：增加离线维护、版本校验和配置恢复。"
    Pop $0
    ${NSD_CreateLabel} 0 39u 100% 28u "权限变化：无新增访问范围。保留个人设置和旧版程序。"
    Pop $0
    ${NSD_CreateLabel} 0 76u 100% 40u "升级前请从托盘退出 flowGo。版本或校验不符时停止升级，旧版仍可使用。"
    Pop $0
    !insertmacro Button "升级"
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function InstallLeave
  ${If} $Current == ""
    ${NSD_GetState} $Menu $0
    ${If} $0 != ${BST_CHECKED}
      StrCpy $Action install
    ${EndIf}
  ${EndIf}
FunctionEnd

!define ARP "Software\Microsoft\Windows\CurrentVersion\Uninstall\flowGo"
Section
  File "/oname=$PLUGINSDIR\flowgo.exe" "${PROGRAM}"
  File "/oname=$PLUGINSDIR\THIRD-PARTY.txt" "${NOTICES}"
  WriteUninstaller "$PLUGINSDIR\Uninstall.exe"
  ${If} $Action == install-menu
    StrCpy $OUTDIR "$INSTDIR"
    CreateShortcut "$PLUGINSDIR\flowGo.lnk" "$INSTDIR\flowgo.exe"
    StrCpy $OUTDIR "$PLUGINSDIR"
  ${EndIf}
  !insertmacro InvokeHelper $Action
  !ifndef TESTROOT
    ReadRegStr $0 HKCU "${ARP}" "UninstallString"
    ${If} $0 == ""
    ${OrIf} $0 == '"$INSTDIR\Uninstall.exe"'
      WriteRegStr HKCU "${ARP}" "DisplayName" "flowGo"
      WriteRegStr HKCU "${ARP}" "DisplayVersion" "${VERSION}"
      WriteRegStr HKCU "${ARP}" "DisplayIcon" "$INSTDIR\flowgo.exe"
      WriteRegStr HKCU "${ARP}" "InstallLocation" "$INSTDIR"
      WriteRegStr HKCU "${ARP}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
      WriteRegDWORD HKCU "${ARP}" "NoModify" 1
      WriteRegDWORD HKCU "${ARP}" "NoRepair" 1
    ${EndIf}
  !endif
SectionEnd

Function un.onInit
  StrCpy $Retries 0
  !insertmacro Init
  ${If} $Current != "${VERSION}"
    !insertmacro StopWith 11 "已安装的版本发生变化，请重新打开当前版本的维护入口。"
  ${EndIf}
  StrCpy $Action keep
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/ROLLBACK" $1
  ${IfNot} ${Errors}
    ${If} $CanRollback != 1
      !insertmacro StopWith 18 "没有可用的旧版本备份。"
    ${EndIf}
    StrCpy $Action rollback
  ${EndIf}
  !ifdef TESTROOT
    ; Silent destructive choices only exist in a test build with a fixed sandbox.
    ${If} ${Silent}
      ClearErrors
      ${GetOptions} $0 "/TESTCACHE" $1
      ${IfNot} ${Errors}
        StrCpy $Action cache
      ${EndIf}
      ClearErrors
      ${GetOptions} $0 "/TESTDATA" $1
      ${IfNot} ${Errors}
        StrCpy $Action data
      ${EndIf}
    ${EndIf}
  !endif
FunctionEnd

Function un.Maintenance
  nsDialogs::Create 1018
  Pop $Dialog
  ${If} $Dialog == error
    !insertmacro StopWith 14 "无法打开维护向导。"
  ${EndIf}
  ${If} $Action == rollback
    !insertmacro MUI_HEADER_TEXT "回退 flowGo" "$Current  →  $Previous  ·  使用本机备份，无需联网"
    ${NSD_CreateLabel} 0 5u 100% 33u "将恢复上一版程序和升级前的界面设置、收藏及别名。当前设置会先单独备份。"
    Pop $0
    ${NSD_CreateLabel} 0 46u 100% 35u "保留当前隐私设置和历史，已撤销的授权不会恢复。快捷执行和参数授权需要重新确认。"
    Pop $0
    ${NSD_CreateLabel} 0 90u 100% 25u "请先从托盘退出 flowGo。回退后如需升级，请重新使用安装包。"
    Pop $0
    !insertmacro Button "确认回退"
  ${Else}
    !insertmacro MUI_HEADER_TEXT "卸载 flowGo" "移除程序和旧版程序备份，默认保留个人数据。"
    ${NSD_CreateCheckbox} 0 6u 100% 16u "清除可重建的文件索引缓存"
    Pop $Cache
    ${NSD_CreateLabel} 12u 25u 94% 20u "保留文件变更历史和应用修复记录。"
    Pop $0
    ${NSD_CreateCheckbox} 0 50u 100% 16u "删除设置、收藏和历史"
    Pop $Data
    ${NSD_CreateLabel} 12u 70u 94% 30u "包括恢复点、剪贴板记录、日志和含个人路径的缓存。删除后无法撤销。"
    Pop $0
    ${NSD_CreateLabel} 0 111u 100% 20u "不会删除已索引的文件或应用。"
    Pop $0
    !insertmacro Button "卸载"
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function un.Confirm
  ${If} $Action != rollback
    StrCpy $Action keep
    ${NSD_GetState} $Cache $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $Action cache
    ${EndIf}
    ${NSD_GetState} $Data $0
    ${If} $0 == ${BST_CHECKED}
      MessageBox MB_YESNO|MB_DEFBUTTON2|MB_ICONEXCLAMATION "永久删除个人数据、恢复点和缓存？此操作无法撤销。" IDYES +2
      Abort
      StrCpy $Action data
    ${EndIf}
  ${EndIf}
FunctionEnd

Section "Uninstall"
  !insertmacro InvokeHelper $Action
  !ifndef TESTROOT
    ReadRegStr $0 HKCU "${ARP}" "UninstallString"
    ${If} $0 == '"$INSTDIR\Uninstall.exe"'
      ${If} $Action == rollback
        WriteRegStr HKCU "${ARP}" "DisplayVersion" "$Previous"
      ${Else}
        DeleteRegValue HKCU "${ARP}" "DisplayVersion"
        DeleteRegValue HKCU "${ARP}" "DisplayName"
        DeleteRegValue HKCU "${ARP}" "DisplayIcon"
        DeleteRegValue HKCU "${ARP}" "InstallLocation"
        DeleteRegValue HKCU "${ARP}" "UninstallString"
        DeleteRegValue HKCU "${ARP}" "NoModify"
        DeleteRegValue HKCU "${ARP}" "NoRepair"
        DeleteRegKey /ifempty HKCU "${ARP}"
      ${EndIf}
    ${EndIf}
  !endif
SectionEnd
