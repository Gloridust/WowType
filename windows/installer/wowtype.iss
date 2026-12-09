; WowType 的 Windows 安装程序（Inno Setup 6）。双击 → 系统问一次管理员权限 → 装到 Program Files、注册输入法、
; 开始菜单放「WowType 设置」；「设置 → 应用」里能卸载。升级直接再装一次新版。
;
; windows/package.sh 先拼好安装包目录（wowtype.dll、wowtype-settings.exe、data\），再用 ISCC 编（CI 的 Windows 任务）：
;   ISCC /DAppVersion=0.6.0 /DArch=x64 /DSourceDir=<安装包目录> /DOutputDir=<输出目录> windows\installer\wowtype.iss
; 产物：WowType-<版本>-windows-<架构>-setup.exe。没有代码签名：下载后第一次运行 SmartScreen 会拦一下（docs/WINDOWS.md）。
;
; 这个文件要存成带 BOM 的 UTF-8（Inno Setup 靠 BOM 认中文）。

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef SourceDir
  #error 要用 /DSourceDir=<windows/package.sh 打的安装包目录> 编
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

[Setup]
; 别改：系统按它认出这是同一个程序（升级、卸载）
AppId={{8AF92801-E722-42A0-A358-07EFD5436DF4}
AppName=WowType
AppVersion={#AppVersion}
AppVerName=WowType {#AppVersion}
AppPublisher=WowType
AppPublisherURL=https://github.com/Gloridust/WowType
AppSupportURL=https://github.com/Gloridust/WowType/issues
AppUpdatesURL=https://github.com/Gloridust/WowType/releases
VersionInfoVersion={#AppVersion}
; 商店应用、开始菜单的搜索框只能载入 Program Files 这类位置的输入法：不让选目录
DefaultDirName={autopf}\WowType
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableWelcomePage=yes
DisableReadyPage=yes
PrivilegesRequired=admin
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
; Windows 10 1803：系统自带 curl.exe（互译）、tar.exe（设置里下载语音模型）
MinVersion=10.0.17134
OutputDir={#OutputDir}
OutputBaseFilename=WowType-{#AppVersion}-windows-{#Arch}-setup
SetupIconFile=..\res\wowtype.ico
UninstallDisplayName=WowType 输入法
UninstallDisplayIcon={app}\wowtype-settings.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; 输入法装在每个应用的进程里：不要去关这些应用（换 DLL 的办法见下面的 [Code]）
CloseApplications=no
RestartApplications=no
ShowLanguageDialog=no

[Languages]
; Inno Setup 没带官方的简体中文，下面 [Messages] 把这个安装程序用得到的几句换成中文
Name: "zh"; MessagesFile: "compiler:Default.isl"

[Messages]
SetupAppTitle=安装 WowType
SetupWindowTitle=安装 %1
UninstallAppTitle=卸载 WowType
UninstallAppFullTitle=卸载 %1
ButtonBack=< 上一步(&B)
ButtonNext=下一步(&N) >
ButtonInstall=安装(&I)
ButtonOK=确定
ButtonCancel=取消
ButtonYes=是(&Y)
ButtonYesToAll=全是(&A)
ButtonNo=否(&N)
ButtonNoToAll=全否(&O)
ButtonFinish=完成(&F)
ButtonBrowse=浏览(&B)…
ExitSetupTitle=退出安装
ExitSetupMessage=安装尚未完成。退出后，可重新运行安装程序。%n%n退出安装？
AdminPrivilegesRequired=安装 WowType 需要管理员权限。请以管理员身份重新运行安装程序。
WizardInstalling=正在安装
InstallingLabel=正在安装 [name]，请稍候。
FinishedHeadingLabel=安装完成
FinishedLabelNoIcons=已安装 [name]。%n%n按 Win + 空格选择 WowType。右键单击任务栏的「中」图标可打开设置。
FinishedLabel=已安装 [name]。%n%n按 Win + 空格选择 WowType。若列表中没有 WowType，请前往 Windows 的语言与键盘设置。请重新打开正在运行的应用以使用新版本。
ClickFinish=选择「完成」关闭安装程序。
FinishedRestartLabel=重启电脑后才能完成安装。是否立即重启？
FinishedRestartMessage=重启电脑后才能完成安装。%n%n是否立即重启？
YesRadio=现在重启(&Y)
NoRadio=稍后重启(&N)
StatusClosingApplications=正在关闭应用……
StatusCreateDirs=正在创建文件夹…
StatusExtractFiles=正在复制文件……
StatusCreateIcons=正在创建快捷方式…
StatusRegisterFiles=正在注册输入法……
StatusSavingUninstall=正在保存卸载信息…
StatusRunProgram=正在完成安装…
StatusRollback=正在撤销本次安装的更改…
ConfirmUninstall=卸载 %1？设置和学习记录会保留。
OnlyAdminCanUninstall=卸载需要管理员权限。
UninstallStatusLabel=正在从这台电脑上卸载 %1，请稍等。
UninstalledAll=已卸载 %1。
UninstalledMost=已卸载 %1。%n%n重启电脑后将删除仍被应用占用的文件。
UninstalledAndNeedsRestart=重启电脑后才能完成卸载。%n%n是否立即重启？
WizardUninstalling=正在卸载
StatusUninstalling=正在卸载 %1……
WindowsVersionNotSupported=WowType 要 Windows 10 1803 或更新的版本。
OnlyOnTheseArchitectures=这个安装程序只能装在这些处理器的 Windows 上：%n%n%1

[InstallDelete]
; 以前升级时换下来的旧文件：现在没人用了就删掉（还被用着的删不掉，留到下一次）
Type: files; Name: "{app}\wowtype.dll.old-*"
Type: files; Name: "{app}\wowtype-settings.exe.old-*"

[Files]
; regserver：装好后调 DllRegisterServer（COM 类、简体中文的输入法配置、能力类别），卸载时先注销
Source: "{#SourceDir}\wowtype.dll"; DestDir: "{app}"; Flags: ignoreversion regserver uninsrestartdelete
Source: "{#SourceDir}\wowtype-settings.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\data\*"; DestDir: "{app}\data"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\WowType 设置"; Filename: "{app}\wowtype-settings.exe"

[Run]
; Windows 不允许安装程序静默替用户选定当前输入法；提供可选入口，由用户在系统设置中完成。
Filename: "{win}\explorer.exe"; Parameters: "ms-settings:regionlanguage"; Description: "打开 Windows 键盘设置，选择 WowType"; Flags: postinstall skipifsilent unchecked runasoriginaluser
Filename: "{app}\wowtype-settings.exe"; Description: "打开 WowType 设置"; Flags: postinstall nowait skipifsilent unchecked

[UninstallRun]
; 卸载程序总是以管理员身份跑（不能换回原来的用户）：一般就是同一个账户，从它的键盘列表里去掉
Filename: "{app}\wowtype-settings.exe"; Parameters: "--disable-input"; RunOnceId: "DisableInput"; Flags: waituntilterminated

[UninstallDelete]
Type: files; Name: "{app}\wowtype.dll.old-*"
Type: files; Name: "{app}\wowtype-settings.exe.old-*"

[Code]
var
  InputRegistrationFailed: Boolean;

// 正在用着输入法的应用锁着旧的 wowtype.dll：不能覆盖，但能改名。改了名，新的照样装上，
// 这些应用重开以后用新的（和 install.ps1 一样）。
// 开着的设置窗口（设置窗口里点「下载并安装」时它自己先退出，手动运行安装程序时可能还开着）也一样换下来。
procedure MoveAside(const Name: String);
var
  Path, Old: String;
begin
  Path := ExpandConstant('{app}\') + Name;
  if FileExists(Path) then
  begin
    Old := Path + '.old-' + GetDateTimeString('yyyymmddhhnnss', #0, #0);
    if not RenameFile(Path, Old) then
      Log('换不下旧的 ' + Path);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if CurStep = ssInstall then
  begin
    MoveAside('wowtype.dll');
    MoveAside('wowtype-settings.exe');
  end;
  if CurStep = ssPostInstall then
  begin
    ResultCode := -1;
    try
      InputRegistrationFailed := not ExecAsOriginalUser(
        ExpandConstant('{app}\wowtype-settings.exe'), '--enable-input', '', SW_HIDE,
        ewWaitUntilTerminated, ResultCode);
      if ResultCode <> 0 then
        InputRegistrationFailed := True;
    except
      InputRegistrationFailed := True;
    end;
    if InputRegistrationFailed then
    begin
      Log('无法将 WowType 加入安装用户的输入法列表，代码：' + IntToStr(ResultCode));
      if not WizardSilent then
        MsgBox('WowType 已安装，但未能添加到当前用户的输入法列表。请使用需要启用 WowType 的账户按 Win + R，运行以下命令重试：' + #13#10 + '"' + ExpandConstant('{app}\wowtype-settings.exe') + '" --enable-input', mbError, MB_OK);
    end;
  end;
end;

function GetCustomSetupExitCode: Integer;
begin
  if InputRegistrationFailed then
    Result := 100
  else
    Result := 0;
end;
