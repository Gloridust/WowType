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
#define SharedSettings FileExists(SourceDir + "\wowtype-settings-ui.exe")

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
SetupMutex=WowTypeSetup,Global\WowTypeSetup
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
Type: files; Name: "{app}\wowtype-settings-ui.exe.old-*"

[Files]
; regserver：装好后调 DllRegisterServer（COM 类、简体中文的输入法配置、能力类别），卸载时先注销
Source: "{#SourceDir}\wowtype.dll"; DestDir: "{app}"; Flags: ignoreversion regserver uninsrestartdelete
Source: "{#SourceDir}\wowtype-settings.exe"; DestDir: "{app}"; Flags: ignoreversion
#if SharedSettings
Source: "{#SourceDir}\wowtype-settings-ui.exe"; DestDir: "{app}"; Flags: ignoreversion uninsrestartdelete
#endif
Source: "{#SourceDir}\README.txt"; DestDir: "{app}"; Flags: ignoreversion; BeforeInstall: SavePreviousPayloadFile
Source: "{#SourceDir}\data\*"; DestDir: "{app}\data"; Flags: ignoreversion recursesubdirs; BeforeInstall: SavePreviousPayloadFile

[Icons]
Name: "{autoprograms}\WowType 设置"; Filename: "{app}\wowtype-settings.exe"
#if SharedSettings
Name: "{autoprograms}\WowType 统一设置（预览）"; Filename: "{app}\wowtype-settings-ui.exe"; WorkingDir: "{app}"
#endif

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
Type: files; Name: "{app}\wowtype-settings-ui.exe.old-*"

[Code]
type
  PreviousFile = record
    Path: String;
    Backup: String;
    IsBinary: Boolean;
  end;

var
  InputRegistrationFailed: Boolean;
  NewFilesInstalled: Boolean;
  InputMethodNotReplaced: Boolean;
  PreviousFiles: array of PreviousFile;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\data')) then
    Result := '安装位置的数据目录被同名文件占用。请移开该文件后重试。'
  else if DirExists(ExpandConstant('{app}\wowtype.dll')) or
          DirExists(ExpandConstant('{app}\wowtype-settings.exe')) or
#if SharedSettings
          DirExists(ExpandConstant('{app}\wowtype-settings-ui.exe')) or
#endif
          DirExists(ExpandConstant('{app}\data\lexicon.tsv')) or
          DirExists(ExpandConstant('{app}\data\english.txt')) then
    Result := '安装位置的程序文件或词库文件被同名目录占用。请移开该目录后重试。';
end;

function UnusedPath(const Prefix: String): String;
var
  Base: String;
  Suffix: Integer;
begin
  Base := Prefix + GetDateTimeString('yyyymmddhhnnss', #0, #0);
  Result := Base;
  Suffix := 0;
  while FileExists(Result) or DirExists(Result) do
  begin
    Suffix := Suffix + 1;
    Result := Base + '-' + IntToStr(Suffix);
  end;
end;

// 已加载的 DLL 和设置程序通常仍可改名。安装成功前使用独立备份名称，以免被旧文件清理删除。
procedure SavePreviousFile(const Path: String; IsBinary: Boolean);
var
  Candidate: String;
  Index: Integer;
begin
  if FileExists(Path) then
  begin
    Candidate := UnusedPath(Path + '.backup-');
    if not RenameFile(Path, Candidate) then
      RaiseException('无法替换旧版的 ' + ExtractFileName(Path) + '。请关闭仍在使用 WowType 的应用后重试。');
    Index := GetArrayLength(PreviousFiles);
    SetArrayLength(PreviousFiles, Index + 1);
    PreviousFiles[Index].Path := Path;
    PreviousFiles[Index].Backup := Candidate;
    PreviousFiles[Index].IsBinary := IsBinary;
  end;
end;

procedure SavePreviousPayloadFile;
begin
  SavePreviousFile(ExpandConstant(CurrentFileName), False);
end;

procedure RestorePreviousFile(const FileEntry: PreviousFile);
var
  Message: String;
begin
  if RenameFile(FileEntry.Backup, FileEntry.Path) then
    Log('已恢复旧版文件：' + FileEntry.Path)
  else
  begin
    Message := '无法恢复旧版的 ' + ExtractFileName(FileEntry.Path) + '。旧文件保留在：' + #13#10 + FileEntry.Backup;
    Log(Message);
    SuppressibleMsgBox(Message, mbError, MB_OK, IDOK);
  end;
end;

procedure DeinitializeSetup;
var
  Index: Integer;
begin
  if not NewFilesInstalled then
    for Index := GetArrayLength(PreviousFiles) - 1 downto 0 do
      RestorePreviousFile(PreviousFiles[Index]);
end;

procedure FinishReplacingFiles;
var
  Index: Integer;
  FileEntry: PreviousFile;
  Removed: Boolean;
begin
  NewFilesInstalled := True;
  for Index := 0 to GetArrayLength(PreviousFiles) - 1 do
  begin
    FileEntry := PreviousFiles[Index];
    // 跳过复制错误时，Inno 可以继续安装，目标文件仍然缺失。
    if not FileExists(FileEntry.Path)
#if !SharedSettings
      and (CompareText(FileEntry.Path, ExpandConstant('{app}\wowtype-settings-ui.exe')) <> 0)
#endif
    then
    begin
      RestorePreviousFile(FileEntry);
      Continue;
    end;
    if FileEntry.IsBinary then
      Removed := RenameFile(FileEntry.Backup, UnusedPath(FileEntry.Path + '.old-'))
    else
      Removed := DeleteFile(FileEntry.Backup);
    if not Removed then
      Log('已安装新版，旧文件保留在：' + FileEntry.Backup);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if CurStep = ssInstall then
  begin
    SavePreviousFile(ExpandConstant('{app}\wowtype.dll'), True);
    SavePreviousFile(ExpandConstant('{app}\wowtype-settings.exe'), True);
    SavePreviousFile(ExpandConstant('{app}\wowtype-settings-ui.exe'), True);
  end;
  if CurStep = ssPostInstall then
  begin
    InputMethodNotReplaced := not FileExists(ExpandConstant('{app}\wowtype.dll'));
    FinishReplacingFiles;
#if !SharedSettings
    DeleteFile(ExpandConstant('{autoprograms}\WowType 统一设置（预览）.lnk'));
#endif
    if InputMethodNotReplaced then
    begin
      Log('未安装新版输入法，本次安装未完成 TSF 注册。');
      if not WizardSilent then
        MsgBox('本次安装未完成。新版输入法文件未能写入，安装程序未重新注册输入法。请关闭正在使用 WowType 的应用，再运行安装程序。', mbError, MB_OK);
      Exit;
    end;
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

procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpFinished) and InputMethodNotReplaced then
  begin
    WizardForm.FinishedHeadingLabel.Caption := '安装未完成';
    WizardForm.FinishedLabel.Caption := '新版输入法文件未能写入。请关闭正在使用 WowType 的应用，再运行安装程序。';
  end;
end;

function GetCustomSetupExitCode: Integer;
begin
  if InputMethodNotReplaced then
    Result := 101
  else if InputRegistrationFailed then
    Result := 100
  else
    Result := 0;
end;
