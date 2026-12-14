; WowType 的 Windows 安装程序（NSIS 3）。双击 → 系统问一次管理员权限 → 装到 Program Files、注册输入法、
; 开始菜单放「WowType 设置」；「设置 → 应用」里能卸载。升级直接再装一次新版。
;
; 和 windows/installer/wowtype.iss（Inno）等价。x64 包同时装 64 位 wowtype.dll 和 32 位 wowtype-x86.dll：
; x64 系统里 32 位程序只能载入 32 位输入法。两个共用同一个 CLSID，64 位走原生 CLSID、32 位走 Wow6432Node：
;   - 64 位 DLL 用 64 位 regsvr32（32 位安装器里要用 Sysnative 才能调到 64 位的）
;   - 32 位 DLL 用 SysWOW64\regsvr32
;
; 用 windows/package.sh 拼好安装包目录（wowtype.dll、wowtype-x86.dll、wowtype-settings.exe、data\、README.txt），再用：
;   makensis /DAPP_VERSION=0.7.18 /DARCH=x64 /DSOURCE_DIR=<安装包目录> /DOUT_DIR=<输出目录> windows\installer\wowtype.nsi
; 产物：WowType-<版本>-windows-<架构>-setup.exe。
;
; 这个文件要存成带 BOM 的 UTF-8（NSIS 靠 BOM 认中文）。

Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!include "LogicLib.nsh"

!ifndef APP_VERSION
  !define APP_VERSION "0.0.0"
!endif
!ifndef ARCH
  !define ARCH "x64"
!endif
!ifndef SOURCE_DIR
  !error "要用 /DSOURCE_DIR=<windows/package.sh 打的安装包目录> 编"
!endif
!ifndef OUT_DIR
  !define OUT_DIR "."
!endif

Name "WowType"
OutFile "${OUT_DIR}\WowType-${APP_VERSION}-windows-${ARCH}-setup.exe"
InstallDir "$PROGRAMFILES64\WowType"
InstallDirRegKey HKLM "Software\WowType" "InstallDir"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUninstDetails show
BrandingText "WowType ${APP_VERSION}"

VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "WowType"
VIAddVersionKey "FileDescription" "WowType 输入法安装程序"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
VIAddVersionKey "LegalCopyright" "WowType"

; 现代界面：欢迎、目录、组件都不要，直接装 + 完成
!define MUI_ABORTWARNING
!define MUI_ICON "..\res\wowtype.ico"
!define MUI_UNICON "..\res\wowtype.ico"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"

Function .onInit
  ; 卸载项、HKLM 的键都写 64 位视图
  SetRegView 64
  ; 已经有 WowType 开着设置窗口在跑？不管，继续装（输入法在每个应用里，不要关应用）
FunctionEnd

Function un.onInit
  SetRegView 64
FunctionEnd

Section "WowType" SecMain
  ; 升级：正在用着输入法的应用锁着旧的 wowtype.dll，不能覆盖，但能改名。改成 .old-<tick>，新的照样装上，
  ; 这些应用重开以后用新的；下一次安装时删掉换下来的。
  System::Call 'kernel32::GetTickCount()i.R9'
  Delete "$INSTDIR\wowtype.dll.old-*"
  Delete "$INSTDIR\wowtype-x86.dll.old-*"
  Delete "$INSTDIR\wowtype-settings.exe.old-*"
  Rename "$INSTDIR\wowtype.dll" "$INSTDIR\wowtype.dll.old-$R9"
  Rename "$INSTDIR\wowtype-x86.dll" "$INSTDIR\wowtype-x86.dll.old-$R9"
  Rename "$INSTDIR\wowtype-settings.exe" "$INSTDIR\wowtype-settings.exe.old-$R9"

  SetOutPath "$INSTDIR"
  File "${SOURCE_DIR}\wowtype.dll"
  File "${SOURCE_DIR}\wowtype-settings.exe"
  File "${SOURCE_DIR}\README.txt"
  ; 32 位输入法（x64 包才带）
  ${If} ${FileExists} "${SOURCE_DIR}\wowtype-x86.dll"
    File "${SOURCE_DIR}\wowtype-x86.dll"
  ${EndIf}
  ; 词库、数据
  SetOutPath "$INSTDIR\data"
  File /r "${SOURCE_DIR}\data\*.*"

  ; 记下安装目录
  WriteRegStr HKLM "Software\WowType" "InstallDir" "$INSTDIR"

  ; 注册：64 位 DLL 用真正的 64 位 regsvr32（32 位安装器里用 Sysnative 才能调到）
  DetailPrint "正在注册 64 位输入法……"
  ${If} ${RunningX64}
    ExecWait '"$WINDIR\Sysnative\regsvr32.exe" /s "$INSTDIR\wowtype.dll"'
    ${If} ${FileExists} "$INSTDIR\wowtype-x86.dll"
      DetailPrint "正在注册 32 位输入法……"
      ExecWait '"$WINDIR\SysWOW64\regsvr32.exe" /s "$INSTDIR\wowtype-x86.dll"'
    ${EndIf}
  ${Else}
    ExecWait '"$SYSDIR\regsvr32.exe" /s "$INSTDIR\wowtype.dll"'
  ${EndIf}

  ; 加进当前用户的键盘列表（没有中文就连中文一起加），Win + 空格就能切到
  DetailPrint "正在把 WowType 加进键盘列表……"
  ExecWait '"$INSTDIR\wowtype-settings.exe" --enable-input'

  ; 开始菜单
  CreateDirectory "$SMPROGRAMS"
  CreateShortcut "$SMPROGRAMS\WowType 设置.lnk" "$INSTDIR\wowtype-settings.exe"

  ; 卸载项
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\WowType" "DisplayName" "WowType 输入法"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\WowType" "DisplayIcon" "$INSTDIR\wowtype-settings.exe"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\WowType" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\WowType" "Publisher" "WowType"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\WowType" "URLInfoAbout" "https://github.com/Gloridust/WowType"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\WowType" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\WowType" "NoModify" 1
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\WowType" "NoRepair" 1
SectionEnd

Section "Uninstall"
  ; 从当前用户的键盘列表里去掉
  ${If} ${FileExists} "$INSTDIR\wowtype-settings.exe"
    ExecWait '"$INSTDIR\wowtype-settings.exe" --disable-input'
  ${EndIf}
  ; 注销输入法（先 32 位，再 64 位）
  ${If} ${RunningX64}
    ${If} ${FileExists} "$INSTDIR\wowtype-x86.dll"
      ExecWait '"$WINDIR\SysWOW64\regsvr32.exe" /s /u "$INSTDIR\wowtype-x86.dll"'
    ${EndIf}
    ExecWait '"$WINDIR\Sysnative\regsvr32.exe" /s /u "$INSTDIR\wowtype.dll"'
  ${Else}
    ExecWait '"$SYSDIR\regsvr32.exe" /s /u "$INSTDIR\wowtype.dll"'
  ${EndIf}

  Delete "$SMPROGRAMS\WowType 设置.lnk"
  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\WowType"
  DeleteRegKey HKLM "Software\WowType"

  ; 正在用着的 DLL 删不掉：留给重启以后
  Delete /REBOOTOK "$INSTDIR\wowtype.dll"
  Delete /REBOOTOK "$INSTDIR\wowtype-x86.dll"
  Delete /REBOOTOK "$INSTDIR\wowtype-settings.exe"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\wowtype.dll.old-*"
  Delete "$INSTDIR\wowtype-x86.dll.old-*"
  Delete "$INSTDIR\wowtype-settings.exe.old-*"
  RMDir /r "$INSTDIR\data"
  RMDir "$INSTDIR"
  ; 学到的词、设置留在 %LOCALAPPDATA%\WowType，不动
SectionEnd
