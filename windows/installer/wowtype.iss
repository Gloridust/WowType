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
ExitSetupMessage=还没装完。现在退出就不装了。%n%n以后可以再运行这个安装程序。%n%n退出吗？
AdminPrivilegesRequired=要用管理员身份安装（注册输入法要写系统设置）。
WizardInstalling=正在安装
InstallingLabel=正在把 [name] 装到这台电脑上，请稍等。
FinishedHeadingLabel=装好了
FinishedLabelNoIcons=[name] 装好了。%n%n按 Win + 空格 切到 WowType 就能打字；任务栏上的「中」按钮右键能打开设置。
FinishedLabel=[name] 装好了，已经加进键盘列表。%n%n按 Win + 空格 切到 WowType 就能打字；开始菜单里的「WowType 设置」能改设置。正在用着的应用重新打开以后用新装的版本。
ClickFinish=点「完成」关掉安装程序。
FinishedRestartLabel=要重启电脑才能装完。现在重启吗？
FinishedRestartMessage=要重启电脑才能装完。%n%n现在重启吗？
YesRadio=现在重启(&Y)
NoRadio=以后再说(&N)
StatusClosingApplications=正在关闭应用……
StatusCreateDirs=正在建目录……
StatusExtractFiles=正在复制文件……
StatusCreateIcons=正在建快捷方式……
StatusRegisterFiles=正在注册输入法……
StatusSavingUninstall=正在记下卸载信息……
StatusRunProgram=快装好了……
StatusRollback=正在撤销已经做了的……
ConfirmUninstall=要卸载 %1 吗？学到的词和设置（在你自己的数据目录里）会留着。
OnlyAdminCanUninstall=要用管理员身份卸载。
UninstallStatusLabel=正在从这台电脑上卸载 %1，请稍等。
UninstalledAll=%1 卸载好了。
UninstalledMost=%1 卸载好了。%n%n有几个文件正被应用用着，重启电脑以后会删掉。
UninstalledAndNeedsRestart=要重启电脑才能卸载干净。%n%n现在重启吗？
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
; 加进当前用户的键盘列表（没有中文就连中文一起加），Win + 空格就能切到；以装的人自己的身份，不是管理员的
Filename: "{app}\wowtype-settings.exe"; Parameters: "--enable-input"; StatusMsg: "正在把 WowType 加进键盘列表……"; Flags: runasoriginaluser waituntilterminated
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
  else
    Result := 0;
end;
