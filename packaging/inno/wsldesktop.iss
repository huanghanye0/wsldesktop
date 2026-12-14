#ifndef AppVersion
  #error AppVersion must be supplied by the release build
#endif
#ifndef NumericVersion
  #error NumericVersion must be supplied by the release build
#endif
#ifndef SourceDir
  #error SourceDir must be supplied by the release build
#endif
#ifndef OutputDir
  #error OutputDir must be supplied by the release build
#endif

[Setup]
AppId={{C1AA5232-0C1D-556A-85CF-81CA0BCE49F9}
AppName=WSLDesktop
AppVersion={#AppVersion}
AppPublisher=huanghanye0
AppPublisherURL=https://github.com/huanghanye0
AppSupportURL=https://github.com/huanghanye0/wsldesktop/issues
AppUpdatesURL=https://github.com/huanghanye0/wsldesktop/releases
DefaultDirName={autopf}\WSLDesktop
DefaultGroupName=WSLDesktop
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableProgramGroupPage=yes
WizardStyle=modern
LicenseFile={#SourceDir}\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename=WSLDesktop-{#AppVersion}-x64-setup
SetupIconFile={#SourceDir}\app-icon.ico
UninstallDisplayIcon={app}\wsldesktop.exe
UninstallDisplayName=WSLDesktop
VersionInfoVersion={#NumericVersion}
VersionInfoProductVersion={#AppVersion}
Compression=lzma2/max
SolidCompression=yes
CloseApplications=no
RestartApplications=no
AppMutex=Local\WSLDesktop.SingleInstance.v1
SetupMutex=Local\WSLDesktop.Setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\wsldesktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\WSLDesktop"; Filename: "{app}\wsldesktop.exe"
Name: "{autodesktop}\WSLDesktop"; Filename: "{app}\wsldesktop.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\wsldesktop.exe"; Description: "{cm:LaunchProgram,WSLDesktop}"; Flags: nowait postinstall skipifsilent runasoriginaluser
Filename: "{app}\wsldesktop.exe"; Flags: nowait runasoriginaluser; Check: ShouldRelaunchAfterSilentUpdate

[CustomMessages]
english.ShutdownTask=WSLDesktop is completing a noninterruptible task. Wait for it to finish, then retry.
chinesesimplified.ShutdownTask=WSLDesktop 正在执行不可中断任务。请等待任务完成后重试。
english.ShutdownDraft=Save or discard the configuration draft in WSLDesktop, then retry.
chinesesimplified.ShutdownDraft=请在 WSLDesktop 中保存或放弃配置草稿后重试。
english.ShutdownActive=Wait for active WSLDesktop operations to finish, then retry.
chinesesimplified.ShutdownActive=请等待 WSLDesktop 中进行的操作完成后重试。
english.ShutdownFailed=Could not negotiate a safe exit with WSLDesktop. Close it after saving your work, then retry.
chinesesimplified.ShutdownFailed=无法与 WSLDesktop 协商安全退出。请保存工作并关闭应用后重试。
english.PurgeTitle=Uninstall WSLDesktop
chinesesimplified.PurgeTitle=卸载 WSLDesktop
english.PurgeDescription=Choose whether to remove WSLDesktop settings and logs from the standard data folder.
chinesesimplified.PurgeDescription=选择是否删除标准数据目录中的 WSLDesktop 设置和日志。
english.PurgeOption=Delete app settings and logs
chinesesimplified.PurgeOption=删除应用设置和日志
english.UninstallCommit=Uninstall
chinesesimplified.UninstallCommit=卸载
english.PurgeProtected=The data folder was kept because it contains protected or unrecognized files. WSL and WSLC resources were preserved.
chinesesimplified.PurgeProtected=数据目录中包含受保护或无法识别的文件，已保留该目录。WSL 和 WSLC 资源保持不变。

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  LxssKey = 'Software\Microsoft\Windows\CurrentVersion\Lxss';
  ReparsePoint = $400;
  DirectoryAttribute = $10;

var
  PurgeData: Boolean;

function GetFileAttributesW(const FileName: String): Cardinal;
  external 'GetFileAttributesW@kernel32.dll stdcall';

function ShutdownError(const Client: String; const OriginalUser: Boolean): String;
var
  ResultCode: Integer;
  Started: Boolean;
begin
  Result := '';
  if OriginalUser then
    Started := ExecAsOriginalUser(Client, '--shutdown-running', '', SW_HIDE,
      ewWaitUntilTerminated, ResultCode)
  else
    Started := Exec(Client, '--shutdown-running', '', SW_HIDE,
      ewWaitUntilTerminated, ResultCode);
  if not Started then begin
    Result := CustomMessage('ShutdownFailed');
    Exit;
  end;
  case ResultCode of
    0: Result := '';
    2: Result := CustomMessage('ShutdownTask');
    3: Result := CustomMessage('ShutdownDraft');
    4: Result := CustomMessage('ShutdownActive');
  else
    Result := CustomMessage('ShutdownFailed');
  end;
end;

function InitializeSetup: Boolean;
var
  ErrorText: String;
begin
  ExtractTemporaryFile('wsldesktop.exe');
  ErrorText := ShutdownError(ExpandConstant('{tmp}\wsldesktop.exe'), True);
  Result := ErrorText = '';
  if not Result then
    SuppressibleMsgBox(ErrorText, mbError, MB_OK, IDOK);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := ShutdownError(ExpandConstant('{tmp}\wsldesktop.exe'), True);
end;

function HasSwitch(const Name: String): Boolean;
var
  Index: Integer;
begin
  Result := False;
  for Index := 1 to ParamCount do
    if CompareText(ParamStr(Index), Name) = 0 then Result := True;
end;

function HasPurgeSwitch: Boolean;
begin
  Result := HasSwitch('/PURGEDATA');
end;

function ShouldRelaunchAfterSilentUpdate: Boolean;
begin
  Result := WizardSilent and HasSwitch('/RELAUNCH');
end;

function AskPurgeData: Boolean;
var
  Form: TSetupForm;
  Description: TNewStaticText;
  Choice: TNewCheckBox;
  Commit, CancelButton: TNewButton;
begin
  Form := CreateCustomForm(ScaleX(440), ScaleY(160), False, False);
  try
    Form.Caption := CustomMessage('PurgeTitle');
    Description := TNewStaticText.Create(Form);
    Description.Parent := Form;
    Description.AutoSize := False;
    Description.WordWrap := True;
    Description.SetBounds(ScaleX(16), ScaleY(16), ScaleX(408), ScaleY(42));
    Description.Caption := CustomMessage('PurgeDescription');
    Choice := TNewCheckBox.Create(Form);
    Choice.Parent := Form;
    Choice.SetBounds(ScaleX(16), ScaleY(64), ScaleX(408), ScaleY(28));
    Choice.Caption := CustomMessage('PurgeOption');
    Choice.Checked := False;
    Commit := TNewButton.Create(Form);
    Commit.Parent := Form;
    Commit.SetBounds(ScaleX(220), ScaleY(116), ScaleX(96), ScaleY(28));
    Commit.Caption := CustomMessage('UninstallCommit');
    Commit.ModalResult := mrOk;
    Commit.Default := True;
    CancelButton := TNewButton.Create(Form);
    CancelButton.Parent := Form;
    CancelButton.SetBounds(ScaleX(328), ScaleY(116), ScaleX(96), ScaleY(28));
    CancelButton.Caption := SetupMessage(msgButtonCancel);
    CancelButton.ModalResult := mrCancel;
    CancelButton.Cancel := True;
    Result := Form.ShowModal = mrOk;
    if Result then PurgeData := Choice.Checked;
  finally
    Form.Free;
  end;
end;

function InitializeUninstall: Boolean;
var
  ErrorText: String;
begin
  ErrorText := ShutdownError(ExpandConstant('{app}\wsldesktop.exe'), False);
  Result := ErrorText = '';
  if not Result then begin
    SuppressibleMsgBox(ErrorText, mbError, MB_OK, IDOK);
    Exit;
  end;
  PurgeData := HasPurgeSwitch;
  if not UninstallSilent and not PurgeData then Result := AskPurgeData;
end;

function RegisteredExecutable(const Command: String): String;
var
  Value: String;
  Quote: Integer;
begin
  Result := '';
  Value := Trim(Command);
  if (Length(Value) < 3) or (Value[1] <> '"') then Exit;
  Delete(Value, 1, 1);
  Quote := Pos('"', Value);
  if Quote > 1 then Result := Copy(Value, 1, Quote - 1);
end;

procedure RemoveOwnedRunEntry;
var
  Command, Current, OwnExecutable: String;
begin
  OwnExecutable := ExpandConstant('{app}\wsldesktop.exe');
  if RegQueryStringValue(HKCU, RunKey, 'WSLDesktop', Command) and
    (CompareText(RegisteredExecutable(Command), OwnExecutable) = 0) and
    RegQueryStringValue(HKCU, RunKey, 'WSLDesktop', Current) and
    (Current = Command) then
      RegDeleteValue(HKCU, RunKey, 'WSLDesktop');
end;

function ContainsRegisteredDistro(const DataRoot: String): Boolean;
var
  Names: TArrayOfString;
  Index: Integer;
  BasePath, DataPrefix, DistroPrefix: String;
begin
  Result := False;
  if not RegKeyExists(HKCU, LxssKey) then Exit;
  if not RegGetSubkeyNames(HKCU, LxssKey, Names) then begin Result := True; Exit; end;
  DataPrefix := AddBackslash(ExpandFileName(DataRoot));
  for Index := 0 to GetArrayLength(Names) - 1 do begin
    if RegQueryStringValue(HKCU, LxssKey + '\' + Names[Index], 'BasePath', BasePath) then begin
      if Copy(BasePath, 1, 4) = '\??\' then Delete(BasePath, 1, 4);
      if Copy(BasePath, 1, 4) = '\\?\' then Delete(BasePath, 1, 4);
      DistroPrefix := AddBackslash(ExpandFileName(BasePath));
      if (CompareText(Copy(DistroPrefix, 1, Length(DataPrefix)), DataPrefix) = 0) or
        (CompareText(Copy(DataPrefix, 1, Length(DistroPrefix)), DistroPrefix) = 0) then begin
        Result := True;
        Exit;
      end;
    end;
  end;
end;

procedure DeleteOwnedPattern(const Directory, Pattern: String);
var
  Found: TFindRec;
  FileName: String;
begin
  if not DirExists(Directory) or ((GetFileAttributesW(Directory) and ReparsePoint) <> 0) then Exit;
  if FindFirst(AddBackslash(Directory) + Pattern, Found) then begin
    try
      repeat
        if (Found.Attributes and (ReparsePoint or DirectoryAttribute)) = 0 then begin
          FileName := AddBackslash(Directory) + Found.Name;
          if not DeleteFile(FileName) then Log('Could not remove app data: ' + FileName);
        end;
      until not FindNext(Found);
    finally
      FindClose(Found);
    end;
  end;
end;

procedure RemoveOwnedData;
var
  Root: String;
begin
  Root := ExpandConstant('{localappdata}\WSLDesktop');
  if not DirExists(Root) then Exit;
  if ((GetFileAttributesW(Root) and ReparsePoint) <> 0) or ContainsRegisteredDistro(Root) then begin
    if not UninstallSilent then SuppressibleMsgBox(CustomMessage('PurgeProtected'), mbInformation, MB_OK, IDOK);
    Exit;
  end;
  DeleteOwnedPattern(Root, 'settings.json');
  DeleteOwnedPattern(Root, 'settings.json.corrupt.*');
  DeleteOwnedPattern(Root, 'window-state.json');
  DeleteOwnedPattern(Root, 'window-state.json.corrupt.*');
  DeleteOwnedPattern(Root, 'tasks-history.json');
  DeleteOwnedPattern(Root, 'tasks-history.json.corrupt.*');
  DeleteOwnedPattern(Root + '\logs', '*.log');
  DeleteOwnedPattern(Root + '\logs', '*.txt');
  DeleteOwnedPattern(Root + '\migrations', '*.json');
  if (GetFileAttributesW(Root + '\logs') and ReparsePoint) = 0 then RemoveDir(Root + '\logs');
  if (GetFileAttributesW(Root + '\migrations') and ReparsePoint) = 0 then RemoveDir(Root + '\migrations');
  RemoveDir(Root);
end;

procedure CurUninstallStepChanged(const CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then begin
    RemoveOwnedRunEntry;
    if PurgeData then RemoveOwnedData;
  end;
end;
