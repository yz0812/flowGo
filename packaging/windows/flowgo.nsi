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
Caption "flowGo ${VERSION} · 安装向导"
UninstallCaption "flowGo · 维护"
BrandingText "flowGo  ·  Windows x64  ·  本地预览"
SetFont "Microsoft YaHei UI" 9
ShowInstDetails nevershow
ShowUninstDetails nevershow
!define MUI_ICON "${__FILEDIR__}\..\..\crates\flowgo-app\assets\flowgo.ico"
!define MUI_UNICON "${MUI_ICON}"
!define MUI_TEXTCOLOR "076744"
!define MUI_BGCOLOR "EFFAF5"
!define ACCENT "087A50"
!define INK "212B29"
!define MUTED "596A65"
!define PATH_HELP "请选择本机固定磁盘上的可写位置，完整路径须以 flowGo 文件夹结尾，且不超过 200 个字符。请使用空目录或新目录。"
!ifdef TESTROOT
  !define CUSTOM_PARENT "${TESTROOT}\Custom Path\中文目录"
!endif
!include MUI2.nsh
!include LogicLib.nsh
!include nsDialogs.nsh
!include FileFunc.nsh
!include WordFunc.nsh

Var Current
Var Previous
Var CanRollback
Var Action
Var Menu
Var DesktopLink
Var Startup
Var Destination
Var TitleFont
Var LabelFont
Var BrandIcon
Var Installed
Var Cache
Var Data
Var Status
Var Retries
Var AutoUpdate
Var RestartStatus
Var Dialog

Page custom InstallPage InstallLeave
!define MUI_PAGE_CUSTOMFUNCTION_SHOW InstallProgress
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FUNCTION_FULLWINDOW
Page custom SuccessPage LaunchFlowGo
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
      MessageBox MB_OK|MB_ICONEXCLAMATION "程序文件已处理，但部分快捷方式未能创建或移除。已有的同名快捷方式不会被覆盖。"
    SetErrorLevel 16
  ${ElseIf} $Status == 17
    !insertmacro StopWith 17 "已有相同或更高版本。若要重新安装，请先卸载现有版本并保留个人数据。"
  ${ElseIf} $Status == 19
    !insertmacro StopWith 19 "${PATH_HELP}"
  ${ElseIf} $Status == 20
    IfSilent +2
      MessageBox MB_OK|MB_ICONEXCLAMATION "程序文件已处理，但开机自动启动设置未能更新。请在 Windows 的启动应用中检查。"
    SetErrorLevel 20
  ${ElseIf} $Status == 21
    IfSilent +2
      MessageBox MB_OK|MB_ICONEXCLAMATION "程序文件已处理，但部分快捷方式和开机自动启动设置未能更新。请检查快捷方式和 Windows 的启动应用。"
    SetErrorLevel 21
  ${ElseIf} $Status != 0
    !insertmacro StopWith 14 "无法完成维护。请检查剩余空间、目录权限和文件占用，再重新运行安装包。"
  ${EndIf}
!macroend

!ifdef TESTROOT
  !define MODE_PREFIX "fixture-"
!else
  !define MODE_PREFIX ""
!endif

!macro RunHelper Mode
  ClearErrors
  ExecWait '"$PLUGINSDIR\flowgo-maintenance.exe" ${MODE_PREFIX}${Mode} ${VERSION} "$EXEPATH"' $Status
  IfErrors 0 +2
    StrCpy $Status 14
!macroend

!macro InvokeHelper Mode
  !insertmacro RunHelper ${Mode}
  !insertmacro CheckResult
!macroend

!macro Init
  SetShellVarContext current
  !ifdef TESTROOT
    StrCpy $INSTDIR "${TESTROOT}\Local\Programs\flowGo"
  !else
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\flowGo"
    ; Ordinary silent installs remain unsupported. Only the reviewed updater
    ; handoff may run silently, still with the helper's unelevated-user checks.
    ${If} ${Silent}
    ${AndIf} $AutoUpdate != 1
      SetErrorLevel 13
      Quit
    ${EndIf}
  !endif
  InitPluginsDir
  File "/oname=$PLUGINSDIR\flowgo-maintenance.exe" "${HELPER}"
  wait_for_preview:
  !insertmacro RunHelper preview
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
  ReadINIStr $0 "$PLUGINSDIR\summary.ini" versions directory
  ${If} $0 != ""
    StrCpy $INSTDIR $0
    ${If} $INSTDIR S!= $0
      !insertmacro StopWith 11 "安装目录与记录不一致，无法继续。"
    ${EndIf}
  ${EndIf}
!macroend

!macro Button Text
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:${Text}"
!macroend

Function .onInit
  ; Advance past NSIS's implicit "completed" page into our two-action finish page.
  SetAutoClose true
  StrCpy $Retries 0
  StrCpy $AutoUpdate 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/FROMFLOWGO" $1
  ${IfNot} ${Errors}
    StrCpy $Retries 30
  ${EndIf}
  ClearErrors
  ${GetOptions} $0 "/AUTOUPDATE" $1
  ${IfNot} ${Errors}
    StrCpy $AutoUpdate 1
    ${IfNot} ${Silent}
      !insertmacro StopWith 14 "自动更新参数无效。"
    ${EndIf}
    ${If} $Retries == 0
      !insertmacro StopWith 14 "自动更新必须由 flowGo 启动。"
    ${EndIf}
  ${EndIf}
  !insertmacro Init
  StrCpy $Action install
  ${If} $AutoUpdate == 1
    ; Silent mode never visits InstallPage. Require a validated older release.
    ${If} $Current == ""
      !insertmacro StopWith 17 "自动更新仅适用于已安装的旧版本。"
    ${EndIf}
    ${VersionCompare} "$Current" "${VERSION}" $0
    ${If} $0 != 2
      !insertmacro StopWith 17 "自动更新必须是严格升级，不能重新安装、降级或修复。"
    ${EndIf}
  ${EndIf}
  ${If} $Current == ""
    StrCpy $Action install-110
    !ifdef TESTROOT
      ; Silent fixtures do not visit InstallPage or InstallLeave.
      ${If} ${Silent}
        Call ValidateDestination
        !insertmacro CheckResult
      ${EndIf}
    !endif
  ${EndIf}
FunctionEnd

; Pass exactly the reviewed path as data, never as a command-line argument.
Function ValidateDestination
  ClearErrors
  FileOpen $0 "$PLUGINSDIR\destination.txt" w
  IfErrors write_failed
  FileWriteUTF16LE /BOM $0 "$INSTDIR"
  FileClose $0
  IfErrors write_failed
  !insertmacro RunHelper validate
  Return
  write_failed:
    !insertmacro StopWith 14 "无法保存安装位置。请检查临时目录权限和剩余空间。"
FunctionEnd

Function BrowseFolder
  Pop $0
  !ifdef TESTROOT
    ; Never open a shell picker on the user's desktop in a fixture.
    StrCpy $0 "${CUSTOM_PARENT}"
  !else
    ${NSD_GetText} $Destination $0
    ${GetParent} "$0" $1
    nsDialogs::SelectFolderDialog "选择安装位置，向导会自动添加 flowGo 文件夹" "$1"
    Pop $0
    ${If} $0 == error
    ${OrIf} $0 == ""
      Return
    ${EndIf}
  !endif
  ; A drive root ends with a backslash; a preselected flowGo folder is complete.
  StrCpy $1 $0 1 -1
  ${If} $1 == "\"
    StrCpy $0 $0 -1
  ${EndIf}
  StrCpy $1 $0 7 -7
  ${If} $1 == "\flowGo"
    StrCpy $0 $0 -7
  ${EndIf}
  StrLen $1 $0
  ${If} $1 > 193
    MessageBox MB_OK|MB_ICONEXCLAMATION "${PATH_HELP}"
    Return
  ${EndIf}
  ${NSD_SetText} $Destination "$0\flowGo"
FunctionEnd

; Full-width pages share the installer's real application icon and native footer.
!macro BrandPage
  nsDialogs::Create 1044
  Pop $Dialog
  ${If} $Dialog == error
    !insertmacro StopWith 14 "无法打开安装向导。"
  ${EndIf}
  SetCtlColors $Dialog "${INK}" FFFFFF
  EnableWindow $mui.Button.Back 0
  ShowWindow $mui.Button.Back ${SW_HIDE}
  ${NSD_CreateLabel} 0 0 100% 3u ""
  Pop $0
  SetCtlColors $0 "" 10AD71
!macroend

!macro ShowBrandPage
  Call muiPageLoadFullWindow
  nsDialogs::Show
  Call muiPageUnloadFullWindow
  ${NSD_FreeIcon} $BrandIcon
!macroend

Function InstallPage
  CreateFont $TitleFont "Microsoft YaHei UI" 15 700
  CreateFont $LabelFont "Microsoft YaHei UI" 9 700
  ${If} $Current == ""
    !insertmacro BrandPage
    ${NSD_CreateIcon} 16u 14u 24u 24u ""
    Pop $0
    ${NSD_SetIconFromInstaller} $0 $BrandIcon
    ${NSD_CreateLabel} 44u 9u 160u 18u "安装 flowGo"
    Pop $0
    SendMessage $0 ${WM_SETFONT} $TitleFont 0
    SetCtlColors $0 "${ACCENT}" FFFFFF
    ${NSD_CreateLabel} 44u 29u 267u 13u "仅为当前用户安装，无需管理员权限。"
    Pop $0
    SetCtlColors $0 "${MUTED}" FFFFFF
    nsDialogs::CreateControl STATIC ${DEFAULT_STYLES}|${SS_RIGHT} 0 200u 15u 115u 12u "v${VERSION}  ·  Windows x64"
    Pop $0
    SetCtlColors $0 "${MUTED}" FFFFFF
    ${NSD_CreateLabel} 16u 46u 299u 1u ""
    Pop $0
    SetCtlColors $0 "" DEEBE4
    ${NSD_CreateLabel} 16u 55u 299u 12u "安装位置"
    Pop $0
    SendMessage $0 ${WM_SETFONT} $LabelFont 0
    SetCtlColors $0 "${INK}" FFFFFF
    ${NSD_CreateText} 16u 70u 244u 16u "$INSTDIR"
    Pop $Destination
    ${NSD_CreateBrowseButton} 265u 69u 50u 18u "浏览…"
    Pop $0
    ${NSD_OnClick} $0 BrowseFolder
    ${NSD_CreateLabel} 16u 90u 299u 14u "可直接编辑完整路径，或浏览其他磁盘，自动添加 flowGo 文件夹。"
    Pop $0
    SetCtlColors $0 "${MUTED}" FFFFFF
    ${NSD_CreateLabel} 16u 110u 299u 12u "启动选项"
    Pop $0
    SendMessage $0 ${WM_SETFONT} $LabelFont 0
    SetCtlColors $0 "${INK}" FFFFFF
    ${NSD_CreateCheckbox} 16u 125u 96u 16u "创建桌面快捷方式"
    Pop $DesktopLink
    SetCtlColors $DesktopLink "${INK}" FFFFFF
    ${NSD_Check} $DesktopLink
    ${NSD_CreateCheckbox} 114u 125u 116u 16u "在开始菜单创建快捷方式"
    Pop $Menu
    SetCtlColors $Menu "${INK}" FFFFFF
    ${NSD_Check} $Menu
    ${NSD_CreateCheckbox} 232u 125u 83u 16u "开机自动启动"
    Pop $Startup
    SetCtlColors $Startup "${INK}" FFFFFF
    ${NSD_Uncheck} $Startup
    ${NSD_CreateLabel} 16u 151u 299u 14u "新配置默认索引本机固定磁盘，可在设置中关闭。MCP 默认关闭。"
    Pop $0
    SetCtlColors $0 "${MUTED}" FFFFFF
    ${NSD_CreateLabel} 16u 167u 299u 14u "未签名的本地预览，仅供本机验证。"
    Pop $0
    SetCtlColors $0 "${MUTED}" FFFFFF
    !insertmacro Button "立即安装"
    !insertmacro ShowBrandPage
    Return
  ${EndIf}

  nsDialogs::Create 1018
  Pop $Dialog
  ${If} $Dialog == error
    !insertmacro StopWith 14 "无法打开安装向导。"
  ${EndIf}
  ${VersionCompare} "$Current" "${VERSION}" $0
  ${If} $0 == 2
    !insertmacro MUI_HEADER_TEXT "升级 flowGo" "$Current  →  ${VERSION}"
    ${NSD_CreateLabel} 0 5u 100% 16u "将更新以下位置的程序："
    Pop $0
    ${NSD_CreateLabel} 0 58u 100% 28u "保留个人设置、快捷方式和开机启动选项。"
    Pop $0
    ${NSD_CreateLabel} 0 90u 100% 40u "升级前请从托盘退出 flowGo。版本或签名校验不符时停止升级，旧版仍可使用。"
    Pop $0
    !insertmacro Button "升级"
  ${Else}
    StrCpy $Action existing
    !insertmacro MUI_HEADER_TEXT "已安装 flowGo" "当前版本 $Current，安装包版本 ${VERSION}。"
    ${NSD_CreateLabel} 0 5u 100% 16u "已安装相同或更高版本，安装位置："
    Pop $0
    ${NSD_CreateLabel} 0 58u 100% 44u "若要重新安装或更换安装位置，请先从托盘彻底退出 flowGo，再从 Windows 设置中卸载。卸载时不要勾选「删除设置、收藏和历史」。"
    Pop $0
    !insertmacro Button "关闭"
    ShowWindow $mui.Button.Cancel ${SW_HIDE}
  ${EndIf}
  nsDialogs::CreateControl STATIC ${DEFAULT_STYLES}|${SS_NOPREFIX}|${SS_PATHELLIPSIS} 0 0 25u 100% 21u "$INSTDIR"
  Pop $0
  SetCtlColors $0 "${ACCENT}" transparent
  nsDialogs::Show
FunctionEnd

Function InstallLeave
  ${If} $Action == existing
    SetErrorLevel 17
    Quit
  ${EndIf}
  ${If} $Current != ""
    Return
  ${EndIf}
  ; Compare the native edit length before copying: NSIS variables are bounded
  ; and $INSTDIR also normalizes some characters when interpolated.
  SendMessage $Destination ${WM_GETTEXTLENGTH} 0 0 $0
  ${NSD_GetText} $Destination $1
  StrLen $2 $1
  StrCpy $INSTDIR $1
  ${If} $0 == 0
  ${OrIf} $0 > 200
  ${OrIf} $0 != $2
  ${OrIf} $INSTDIR S!= $1
    StrCpy $Status 19
  ${Else}
    Call ValidateDestination
  ${EndIf}
  ${If} $Status == 19
    MessageBox MB_OK|MB_ICONEXCLAMATION "${PATH_HELP}"
    ${NSD_SetFocus} $Destination
    Abort
  ${EndIf}
  !insertmacro CheckResult
  ${NSD_GetState} $Menu $0
  ${NSD_GetState} $DesktopLink $1
  ${NSD_GetState} $Startup $2
  StrCpy $Action "install-$0$1$2"
FunctionEnd

Function InstallProgress
  ${If} $Current == ""
    !insertmacro MUI_HEADER_TEXT "正在安装 flowGo" "正在准备程序文件和启动选项，请稍候。"
  ${Else}
    !insertmacro MUI_HEADER_TEXT "正在升级 flowGo" "正在校验程序并保留原有配置，请稍候。"
  ${EndIf}
  SendMessage $mui.InstFilesPage.ProgressBar ${PBM_SETBARCOLOR} 0 0x0071AD10
FunctionEnd

!macro Progress Text
  SetDetailsPrint textonly
  DetailPrint "${Text}"
  SetDetailsPrint none
!macroend

Function SuccessPage
  ${If} $Installed != 1
    Abort
  ${EndIf}
  !insertmacro BrandPage
  nsDialogs::CreateControl STATIC ${DEFAULT_STYLES}|${SS_ICON}|${SS_CENTERIMAGE} 0 0 24u 100% 27u ""
  Pop $0
  SetCtlColors $0 "" FFFFFF
  ${NSD_SetIconFromInstaller} $0 $BrandIcon
  StrCpy $1 "flowGo 安装成功"
  ${If} $Current != ""
    StrCpy $1 "flowGo 升级成功"
  ${EndIf}
  nsDialogs::CreateControl STATIC ${DEFAULT_STYLES}|${SS_CENTER} 0 0 58u 100% 22u "$1"
  Pop $0
  SendMessage $0 ${WM_SETFONT} $TitleFont 0
  SetCtlColors $0 "${ACCENT}" FFFFFF
  nsDialogs::CreateControl STATIC ${DEFAULT_STYLES}|${SS_CENTER} 0 0 90u 100% 15u "打开 flowGo，开始搜索应用、文件和命令。"
  Pop $0
  SetCtlColors $0 "${INK}" FFFFFF
  nsDialogs::CreateControl STATIC ${DEFAULT_STYLES}|${SS_CENTER} 0 0 109u 100% 15u "以后可通过唤醒快捷键或系统托盘随时打开。"
  Pop $0
  SetCtlColors $0 "${MUTED}" FFFFFF
  nsDialogs::CreateControl STATIC ${DEFAULT_STYLES}|${SS_CENTER}|${SS_NOPREFIX}|${SS_PATHELLIPSIS} 0 16u 149u 299u 16u "$INSTDIR"
  Pop $0
  SetCtlColors $0 "${MUTED}" FFFFFF
  ; The native Cancel button and window close both mean "later" after a
  ; successful transaction. Preserve its success or nonfatal warning code.
  SetErrorLevel $Status
  EnableWindow $mui.Button.Cancel 1
  ${NSD_SetText} $mui.Button.Cancel "稍后启动"
  !insertmacro Button "立即体验"
  !insertmacro ShowBrandPage
FunctionEnd

Function LaunchFlowGo
  ; Only the final page's affirmative button invokes its leave callback.
  !ifndef TESTROOT
    IfSilent done
    ${If} $Installed == 1
      StrCpy $OUTDIR "$INSTDIR"
      ClearErrors
      Exec '"$INSTDIR\flowgo.exe" --show'
      ${If} ${Errors}
        MessageBox MB_OK|MB_ICONEXCLAMATION "安装已完成，但无法打开 flowGo。请检查安装目录后重试。"
        Abort
      ${EndIf}
    ${EndIf}
    done:
  !endif
FunctionEnd

; This path is deliberately separate from the interactive finish-page action.
; Exec does not wait for the desktop's lifetime; --background never opens search.
Function RestartInstalled
  !ifdef TESTROOT
    ; Unlike interactive fixture installs, updater tests exercise a real launch.
    ; Redirect every discovery/profile root before starting the pinned program.
    !macro FixtureEnvironment Name Value
      System::Call 'kernel32::SetEnvironmentVariableW(w "${Name}", w "${Value}")'
    !macroend
    !insertmacro FixtureEnvironment LOCALAPPDATA "${TESTROOT}\Local"
    !insertmacro FixtureEnvironment APPDATA "${TESTROOT}\Local"
    !insertmacro FixtureEnvironment USERPROFILE "${TESTROOT}\Local"
    !insertmacro FixtureEnvironment ProgramData "${TESTROOT}\Local"
    !insertmacro FixtureEnvironment PUBLIC "${TESTROOT}\Local"
    !insertmacro FixtureEnvironment ProgramFiles "${TESTROOT}\Local"
    !insertmacro FixtureEnvironment "ProgramFiles(x86)" "${TESTROOT}\Local"
    !insertmacro FixtureEnvironment PATH "${TESTROOT}\Local"
    !insertmacro FixtureEnvironment FLOWGO_FIXTURE "${TESTROOT}\Local"
  !endif
  StrCpy $OUTDIR "$INSTDIR"
  ClearErrors
  Exec '"$INSTDIR\flowgo.exe" --background'
  ${If} ${Errors}
    ; The transaction has completed; never undo it just because launch failed.
    StrCpy $Status 14
  ${EndIf}
  SetErrorLevel $Status
FunctionEnd

Function RecoverAutoUpdate
  ; No manual file restoration, rollback, kill, or guessed executable paths.
  ; Reopening preview reconciles an interrupted transaction and validates the
  ; complete live bundle. Restart only the original release at its original path.
  ${If} $AutoUpdate != 1
    Return
  ${EndIf}
  StrCpy $RestartStatus $Status
  Delete "$PLUGINSDIR\summary.ini"
  Delete "$PLUGINSDIR\preview.json"
  !insertmacro RunHelper preview
  ${If} $Status == 0
    ReadINIStr $0 "$PLUGINSDIR\summary.ini" versions current
    ReadINIStr $1 "$PLUGINSDIR\summary.ini" versions directory
    ${If} $0 == $Current
    ${AndIf} $1 S== $INSTDIR
    ${AndIf} $Current != ""
      Call RestartInstalled
    ${EndIf}
  ${EndIf}
  ; Report the original failure even when recovery or restart also failed.
  StrCpy $Status $RestartStatus
  SetErrorLevel $Status
FunctionEnd

!define ARP "Software\Microsoft\Windows\CurrentVersion\Uninstall\flowGo"
Section
  !insertmacro Progress "正在解压程序文件…"
  File "/oname=$PLUGINSDIR\flowgo.exe" "${PROGRAM}"
  File "/oname=$PLUGINSDIR\THIRD-PARTY.txt" "${NOTICES}"
  WriteUninstaller "$PLUGINSDIR\Uninstall.exe"
  StrCpy $0 $Action 2 8
  ${If} $Current == ""
  ${AndIf} $0 != "00"
    !insertmacro Progress "正在准备快捷方式…"
    StrCpy $OUTDIR "$INSTDIR"
    CreateShortcut "$PLUGINSDIR\flowGo.lnk" "$INSTDIR\flowgo.exe" "--show"
    StrCpy $OUTDIR "$PLUGINSDIR"
  ${EndIf}
  !insertmacro Progress "正在校验并安装 flowGo…"
  !insertmacro RunHelper $Action
  ${If} $AutoUpdate == 1
  ${AndIf} $Status != 0
  ${AndIf} $Status != 16
  ${AndIf} $Status != 20
  ${AndIf} $Status != 21
    Call RecoverAutoUpdate
  ${EndIf}
  !insertmacro CheckResult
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
  StrCpy $Installed 1
  ${If} ${Silent}
  ${AndIf} $AutoUpdate == 1
    Call RestartInstalled
    Quit
  ${EndIf}
  !insertmacro Progress "已完成。"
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
