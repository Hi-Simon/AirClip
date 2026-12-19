; SPDX-License-Identifier: GPL-2.0-only
; 独立桌面版。登录启动仅由用户在应用中选择，卸载时仅撤销自己的启动项。
Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID zlib
CRCCheck force
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "x64.nsh"
!define UNKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\NekoClipDesktop"
!define SHORTCUT "NekoClip 独立版.lnk"
!define PRODUCT "NekoClip ${VERSION}"
Name "${PRODUCT}"
OutFile "${DEST}"
InstallDir "$LOCALAPPDATA\Programs\NekoClip Desktop"
BrandingText "NekoClip · ${VERSION} · Windows x64"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "NekoClip"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "NekoClip 独立版安装程序"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "NekoClip contributors. GPL-2.0-only"
Var portable
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "在 Windows 上安装 NekoClip"
!define MUI_WELCOMEPAGE_TEXT "在同一可信网络的 iPhone 和 Windows 上复制文字、图片和文件。只安装独立版，无需 NekoDrop。$\r$\n$\r$\n请先停止旧版同步，确认临时映像已卸载。使用前需要在手机上开启开发者模式，并明确授权开发配对。安装完成后需要你自行打开程序。$\r$\n$\r$\n配对后自动匹配 iOS 和手机服务，缺少资源时需联网下载约 17 MiB。请确认有权使用相关资源。"
!define MUI_FINISHPAGE_TEXT "从开始菜单打开「NekoClip 独立版」。选择可信网络，按提示与自己的手机配对。需要文件同步时再单独开启文件选项。$\r$\n$\r$\n每天自动检查 GitHub，验签后下次启动安装。可从右上角「更新」关闭。沿用同一 Windows 用户的配对和配置。登录启动需单独开启。"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!define MUI_UNCONFIRMPAGE_TEXT_TOP "请先在 NekoClip 中关闭同步，等手机的临时映像卸载复核完毕，再退出程序。卸载仅移除本版程序、快捷方式和安装记录，保留配对及个人设置，仅清理指向此路径的登录项。"
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "需要支持 x64 的 Windows 系统。" /SD IDOK
    Abort
  ${EndIf}
  SetShellVarContext current
  SetRegView 64
  StrCpy $portable 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/PORTABLE" $1
  ${IfNot} ${Errors}
    StrCpy $portable 1
    Return
  ${EndIf}
  ReadRegStr $0 HKCU "${UNKEY}" "InstallLocation"
  ${If} $0 != ""
    MessageBox MB_OK|MB_ICONSTOP "已安装 NekoClip 独立版。请从主窗口右上角「更新」检查新版。修复安装时请先正常卸载，配对和设置会保留。" /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

; 始终使用一份全新目录，避免把未知文件当作本版程序覆盖。
Section "NekoClip"
  StrLen $0 $INSTDIR
  ${If} $0 < 4
  ${OrIf} $0 > 185
    Goto bad_dir
  ${EndIf}
  StrCpy $0 $INSTDIR 2 1
  StrCmp $0 ":\" 0 bad_dir
  StrCpy $0 $INSTDIR 3
  System::Call 'kernel32::GetDriveTypeW(w r0) i.r1'
  IntCmp $1 3 0 bad_dir bad_dir
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r0'
  IntCmp $0 -1 create
  IntOp $1 $0 & 0x410
  IntCmp $1 16 0 bad_dir bad_dir
  FindFirst $0 $1 "$INSTDIR\*.*"
find_next:
  StrCmp $1 "" done_search
  StrCmp $1 "." skip_name
  StrCmp $1 ".." skip_name
  FindClose $0
  Goto bad_dir
skip_name:
  FindNext $0 $1
  Goto find_next
done_search:
  FindClose $0
  Goto create
bad_dir:
  MessageBox MB_OK|MB_ICONSTOP "请选择本机固定磁盘上的空目录。请勿使用已有程序目录、符号链接或过长路径。" /SD IDOK
  SetErrorLevel 11
  Abort
create:
  SetOverwrite off
  ClearErrors
  SetOutPath "$INSTDIR"
  File "${SRC}\NekoClipDesktop.exe"
  File "${SRC}\请先阅读.txt"
  File "${SRC}\LICENSE"
  File "${SRC}\NOTICE.txt"
  SetOutPath "$INSTDIR\licenses"
  File "${SRC}\licenses\LINKING-EXCEPTION.txt"
  File "${SRC}\licenses\idevice.txt"
  File "${SRC}\licenses\dependencies.txt"
  SetOutPath "$INSTDIR"
  WriteINIStr "$INSTDIR\NekoClip.install" "NekoClip" "Package" "Desktop-stable-1"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  IfErrors failed
  ${If} $portable == 0
    CreateShortCut "$SMPROGRAMS\${SHORTCUT}" "$INSTDIR\NekoClipDesktop.exe"
    WriteRegStr HKCU "${UNKEY}" "DisplayName" "NekoClip 独立版"
    WriteRegStr HKCU "${UNKEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNKEY}" "DisplayIcon" "$INSTDIR\NekoClipDesktop.exe"
    WriteRegStr HKCU "${UNKEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNKEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegDWORD HKCU "${UNKEY}" "EstimatedSize" ${SIZEKB}
    WriteRegDWORD HKCU "${UNKEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNKEY}" "NoRepair" 1
  ${EndIf}
  IfErrors failed
  Goto success
failed:
  MessageBox MB_OK|MB_ICONSTOP "安装未完成，请检查磁盘空间、目录权限及剩余文件。" /SD IDOK
  SetErrorLevel 12
  Abort
success:
SectionEnd

Function un.onInit
  SetShellVarContext current
  SetRegView 64
  ReadINIStr $0 "$INSTDIR\NekoClip.install" "NekoClip" "Package"
  StrCmp $0 "Desktop-stable-1" ok_dir
  MessageBox MB_OK|MB_ICONSTOP "当前目录没有匹配的安装记录，已停止。" /SD IDOK
  SetErrorLevel 14
  Abort
ok_dir:
  ; 不穿过已被替换的目录链接。只移除明确列出的安装文件。
  !macro Guard Path
    System::Call 'kernel32::GetFileAttributesW(w "${Path}") i.r0'
    ${If} $0 != -1
      IntOp $0 $0 & 0x400
      ${If} $0 != 0
        MessageBox MB_OK|MB_ICONSTOP "安装目录已变成链接，停止卸载。" /SD IDOK
        Abort
      ${EndIf}
    ${EndIf}
  !macroend
  !insertmacro Guard "$INSTDIR"
  !insertmacro Guard "$INSTDIR\licenses"
  !insertmacro Guard "$INSTDIR\.nekoclip-update"
FunctionEnd
Section "Uninstall"
  ClearErrors
  Delete "$INSTDIR\NekoClipDesktop.exe"
  IfFileExists "$INSTDIR\NekoClipDesktop.exe" blocked
  ; 只有路径及参数完全匹配才撤销，避免旧版误删另一路径的登录授权。
  ReadRegStr $1 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "NekoClipDesktop"
  ${If} $1 == '"$INSTDIR\NekoClipDesktop.exe" --tray'
    ClearErrors
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "NekoClipDesktop"
    IfErrors blocked
  ${EndIf}
  ClearErrors
  Delete "$INSTDIR\请先阅读.txt"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE.txt"
  Delete "$INSTDIR\licenses\LINKING-EXCEPTION.txt"
  Delete "$INSTDIR\licenses\idevice.txt"
  Delete "$INSTDIR\licenses\dependencies.txt"
  IfErrors blocked
  ReadRegStr $0 HKCU "${UNKEY}" "InstallLocation"
  ${If} $0 == $INSTDIR
    Delete "$SMPROGRAMS\${SHORTCUT}"
    DeleteRegKey HKCU "${UNKEY}"
  ${EndIf}
  ; 只删除升级器的固定临时文件。保留恢复失败的 old-* 与未知用户文件。
  ReadINIStr $2 "$INSTDIR\.nekoclip-update\owner.ini" "NekoClip" "Update"
  StrCmp $2 "Desktop-v1" 0 skip_update_files
  Delete "$INSTDIR\.nekoclip-update\ready.nku"
  Delete "$INSTDIR\.nekoclip-update\download.part"
  Delete "$INSTDIR\.nekoclip-update\apply.exe"
  Delete "$INSTDIR\.nekoclip-update\failed.version"
  Delete "$INSTDIR\.nekoclip-update\failed.nc-tmp"
  ${For} $1 0 6
    Delete "$INSTDIR\.nekoclip-update\new-$1"
  ${Next}
  Delete "$INSTDIR\.nekoclip-update\owner.ini"
  RMDir "$INSTDIR\.nekoclip-update"
skip_update_files:
  Delete "$INSTDIR\NekoClip.install"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR\licenses"
  RMDir "$INSTDIR"
  Goto end
blocked:
  MessageBox MB_OK|MB_ICONSTOP "部分文件正在使用，退出程序后请再次卸载。" /SD IDOK
  SetErrorLevel 13
  Abort
end:
SectionEnd
