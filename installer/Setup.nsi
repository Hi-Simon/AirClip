; SPDX-License-Identifier: GPL-2.0-only
; 图形界面只负责选择目录与启动向导，所有文件操作由检查固定清单的程序执行。
Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID zlib
!include "MUI2.nsh"
!include "x64.nsh"

Name "NekoClip ${VERSION}"
OutFile "${OUTFILE}"
BrandingText "NekoClip  ·  Windows x64"
InstallDir "$LOCALAPPDATA\Programs\NekoClip Desktop ${VERSION}"
Icon "${WORK}\NekoClip.ico"
UninstallIcon "${WORK}\NekoClip.ico"
VIProductVersion "${VERSION}.3"
VIAddVersionKey /LANG=2052 "ProductName" "NekoClip"
VIAddVersionKey /LANG=2052 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=2052 "FileVersion" "${VERSION}.3"
VIAddVersionKey /LANG=2052 "FileDescription" "NekoClip 独立版安装"
VIAddVersionKey /LANG=2052 "LegalCopyright" "NekoClip contributors"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "欢迎安装 NekoClip 独立版"
!define MUI_WELCOMEPAGE_TEXT "在 iPhone 与 Windows 间复制文字、图片和支持的附件。$\r$\n$\r$\n配对后自动识别 iOS 版本及设备服务，按需下载并校验开发资源。需 iOS 17 或更高版本、开发者模式和无线开发配对。具体兼容性取决于机型和系统服务。安装器不含 Apple 映像。$\r$\n$\r$\n安装期间不会连接手机，也不会改变原版 NekoDrop。更新前请先关闭同步、等映像卸载并退出程序。"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "NekoClip 独立版已安装"
!define MUI_FINISHPAGE_TEXT "启用「配对并同步」，在 iPhone 上确认无线开发配对。缺少映像时，程序会按手机信息下载约 17 MiB 的资源。请保持两端解锁并接入同一可信 Wi-Fi。$\r$\n$\r$\n卸载前请先结束同步，然后运行安装目录中的 Uninstall.exe。"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION StartDesktop
!define MUI_FINISHPAGE_RUN_TEXT "启动 NekoClip"
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION AddShortcut
!define MUI_FINISHPAGE_SHOWREADME_TEXT "在桌面创建快捷方式"
!insertmacro MUI_PAGE_FINISH
!define MUI_WELCOMEPAGE_TITLE "卸载 NekoClip 独立版"
!define MUI_WELCOMEPAGE_TEXT "关闭同步，确认临时映像卸载，再从托盘退出程序。$\r$\n$\r$\n卸载只处理本次安装的文件、导入的资源副本和未被修改的桌面快捷方式。原始资源、按用户缓存的映像、用户配置和配对会保留。"
!insertmacro MUI_UNPAGE_WELCOME
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH
!insertmacro MUI_LANGUAGE "SimpChinese"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP|MB_OK "本程序需要 64 位 Windows。" /SD IDOK
    SetErrorLevel 5
    Abort
  ${EndIf}
FunctionEnd

Function StartDesktop
  SetOutPath "$INSTDIR"
  Exec '"$INSTDIR\NekoClip.exe"'
FunctionEnd
Function AddShortcut
  SetOutPath "$INSTDIR"
  ExecWait '"$INSTDIR\NekoClip.exe" --shortcut'
FunctionEnd

Section "NekoClip 独立版" SEC_MAIN
  SetShellVarContext current
  InitPluginsDir
  SetOutPath "$PLUGINSDIR\payload"
  File "${WORK}\payload\NekoClip.exe"
  File "${WORK}\payload\LICENSE"
  File "${WORK}\payload\LINKING-EXCEPTION.txt"
  File "${WORK}\payload\NOTICE.txt"
  File "${WORK}\payload\START.txt"
  WriteUninstaller "$PLUGINSDIR\payload\Uninstall.exe"
  SetOutPath "$PLUGINSDIR\payload\licenses"
  File "${WORK}\payload\licenses\idevice.txt"
  File "${WORK}\payload\licenses\dependencies.txt"
  File "${WORK}\payload\licenses\nsis.txt"
  SetOutPath "$PLUGINSDIR\payload\app"
  File "${WORK}\payload\app\NekoClipDesktop.exe"
  SetOutPath "$PLUGINSDIR\payload"
  DetailPrint "核验程序摘要，保留已导入的匹配资源"
  ClearErrors
  ExecWait '"$PLUGINSDIR\payload\NekoClip.exe" --install "$INSTDIR"' $0
  IfErrors bad
  StrCmp $0 0 ok
bad:
  SetErrorLevel 10
  MessageBox MB_ICONSTOP|MB_OK "未完成安装。请用普通用户运行，退出旧版程序，选择本机的空目录或完好的同版安装目录。请勿在安装目录内放入个人资料。" /SD IDOK
  Abort
ok:
  DetailPrint "安装完成"
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "${WORK}\payload\NekoClip.exe"
  DetailPrint "核验安装清单并移除程序，保留配对和用户配置"
  ClearErrors
  ExecWait '"$PLUGINSDIR\NekoClip.exe" --uninstall "$INSTDIR"' $0
  IfErrors blocked
  StrCmp $0 0 done
blocked:
  SetErrorLevel 11
  MessageBox MB_ICONSTOP|MB_OK "未完成卸载。请用普通用户运行，关闭程序，检查目录内是否有个人文件或被修改的文件。安装清单不符时会停止自动删除。" /SD IDOK
  Abort
done:
  DetailPrint "已卸载 NekoClip 独立版"
SectionEnd
