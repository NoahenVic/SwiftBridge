; build.ps1 passes the Cargo version and the folder containing the two CLIs.
[Setup]
AppName=SwiftBridge
AppVersion={#Version}
AppPublisher=NoahenVic
AppPublisherURL=https://github.com/NoahenVic/SwiftBridge
AppSupportURL=https://github.com/NoahenVic/SwiftBridge/issues
VersionInfoVersion={#Number}
VersionInfoTextVersion={#Version}
VersionInfoProductTextVersion={#Version}
VersionInfoDescription=SwiftBridge Setup
SetupArchitecture=x64
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=lowest
#ifndef TestId
AppId=SwiftBridge
#ifdef SignSetup
SignTool=swiftbridge
SignedUninstaller=yes
#endif
DefaultDirName={localappdata}\Programs\SwiftBridge
ChangesEnvironment=yes
#define EnvironmentKey "Environment"
#define StateKey "Software\SwiftBridge"
#define ShortcutDir "{userprograms}"
#define MachineHive "HKLM"
#define MachineKey "SYSTEM\CurrentControlSet\Control\Session Manager\Environment"
#else
; A test build has its own identity, registry keys, folder and shortcut.
; Nothing passed on the command line to a release can enable this.
AppId={#TestId}
DefaultDirName={src}\Installed app
CreateUninstallRegKey=no
#define EnvironmentKey "Software\" + TestId + "\Environment"
#define StateKey "Software\" + TestId
#define ShortcutDir "{app}"
#define MachineHive "HKCU"
#define MachineKey "Software\" + TestId + "\Machine"
#endif
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
DirExistsWarning=no
RestartApplications=no
UninstallDisplayIcon={app}\swiftbridge.exe
UninstallDisplayName=SwiftBridge
OutputBaseFilename=SwiftBridge-Setup
SetupIconFile=..\assets\icon.ico
WizardStyle=modern dynamic polar
WizardSizePercent=110,100
WizardSmallImageFile=..\assets\icon.png
WizardImageFile=..\assets\icon.png
Compression=lzma2
SolidCompression=yes

[Messages]
WizardSelectTasks=Install SwiftBridge {#Version}
SelectTasksDesc=Build native iOS apps from Windows.
SelectTasksLabel2=Setup will add a shortcut to your Start menu.
FinishedHeadingLabel=SwiftBridge is ready
FinishedLabel=Open SwiftBridge from the Start menu to get started.

[Tasks]
Name: "addtopath"; Description: "Add SwiftBridge to my PATH"; GroupDescription: "Use sb and swiftbridge in any terminal"

[Files]
Source: "..\target\{#Profile}\swiftbridge.exe"; DestDir: "{app}"; Flags: replacesameversion
Source: "..\target\{#Profile}\sb.exe"; DestDir: "{app}"; Flags: replacesameversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "SwiftBridge-LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{#ShortcutDir}\SwiftBridge"; Filename: "{app}\swiftbridge.exe"; WorkingDir: "{userdocs}"

[Registry]
; Record ownership only when we add the entry. A previous install.ps1 or a
; manual PATH entry must survive both a reinstall and an uninstall.
Root: HKCU; Subkey: "{#StateKey}"; ValueType: string; ValueName: "AddedPath"; ValueData: "{app}"; Tasks: addtopath; Check: NeedsPath; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKCU; Subkey: "{#StateKey}"; ValueType: string; ValueName: "EmptyPath"; ValueData: "{code:EmptyPath}"; Tasks: addtopath; Check: NeedsPath; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKCU; Subkey: "{#EnvironmentKey}"; ValueType: expandsz; ValueName: "Path"; ValueData: "{code:PathForSetup}"; Tasks: addtopath; Check: NeedsPath; Flags: preservestringtype

[Code]
const
  EnvironmentKey = '{#EnvironmentKey}';
  StateKey = '{#StateKey}';

var
  Conflict: String;

function ExpandEnvironmentStrings(Src, Dest: String; Size: Cardinal): Cardinal;
  external 'ExpandEnvironmentStringsW@kernel32.dll stdcall';
function RegGetValue(Key: HKEY; Subkey, Name: String; Flags: Cardinal;
  var Kind: Cardinal; Data, Size: NativeUInt): Integer;
  external 'RegGetValueW@advapi32.dll stdcall';

procedure InitializeWizard;
begin
  with WizardForm.WizardSmallBitmapImage do begin
    Top := ScaleY(8);
    Width := Height - 2 * Top;
    Height := Width;
  end;
  { The logo on the last page is square, unlike the default side panel. }
  with WizardForm.WizardBitmapImage2 do begin
    Align := alNone;
    Anchors := [akLeft, akTop];
    Left := Width div 6;
    Width := Width - 2 * Left;
    Height := Width;
    Top := (Parent.Height - Height) div 2;
  end;
end;

function UserConflict: String; forward;

procedure CurPageChanged(Page: Integer);
var
  MoveBy: Integer;
begin
  if Page = wpSelectTasks then with WizardForm do begin
    NextButton.Caption := SetupMessage(msgButtonInstall);
    SelectTasksLabel.Caption := SetupMessage(msgSelectTasksLabel2) + #13#10#13#10 +
      'Installation folder' + #13#10 + WizardDirValue;
    if UserConflict <> '' then
      SelectTasksLabel.Caption := SelectTasksLabel.Caption + #13#10#13#10 +
        'Another command uses the same name. Setup will put SwiftBridge first when adding it to your user PATH.';
    MoveBy := SelectTasksLabel.AdjustHeight;
    TasksList.Top := TasksList.Top + MoveBy;
    TasksList.Height := TasksList.Height - MoveBy;
  end;
  if (Page = wpFinished) and not WizardForm.YesRadio.Visible then with WizardForm do begin
    if Conflict <> '' then
      FinishedLabel.Caption :=
        'An earlier PATH entry still takes priority. Open SwiftBridge from the Start menu.'#13#10#13#10 +
        'In a new terminal, run where.exe sb and where.exe swiftbridge to find the conflicting program.'
    else if WizardIsTaskSelected('addtopath') then
      FinishedLabel.Caption :=
        'Close any open terminal windows. Open a new terminal and type sb or swiftbridge.'#13#10#13#10 +
        'Run sb doctor to check your setup.';
    FinishedHeadingLabel.Caption := SetupMessage(msgFinishedHeadingLabel);
    FinishedLabel.AdjustHeight;
    FinishedHeadingLabel.AdjustHeight;
    FinishedHeadingLabel.Top := (FinishedPage.Height - FinishedHeadingLabel.Height -
      ScaleY(12) - FinishedLabel.Height) div 2;
    FinishedLabel.Top := FinishedHeadingLabel.Top + FinishedHeadingLabel.Height + ScaleY(12);
  end;
end;

function IsNewer(Name: String; Bundled: Int64): Boolean;
var
  Installed: Int64;
begin
  Result := GetPackedVersion(ExpandConstant('{app}\') + Name, Installed) and
    (ComparePackedVersion(Installed, Bundled) > 0);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Bundled: Int64;
begin
  Result := '';
  if WizardIsTaskSelected('addtopath') and (Pos(';', ExpandConstant('{app}')) > 0) then
    Result := 'The installation folder contains a semicolon. Go back and clear the PATH box.'
  else if StrToVersion('{#Number}', Bundled) and
    (IsNewer('swiftbridge.exe', Bundled) or IsNewer('sb.exe', Bundled)) then
    Result := 'A newer version of SwiftBridge is already installed. Use the latest installer.';
end;

function UserPath: String;
begin
  Result := '';
  if not RegQueryStringValue(HKCU, EnvironmentKey, 'Path', Result) then
    if RegValueExists(HKCU, EnvironmentKey, 'Path') then
      RaiseException('Could not read your PATH. Run Setup again with the PATH box cleared.');
end;

function PathType(Hive: HKEY; Key: String): Cardinal;
begin
  { RRF_NOEXPAND lets us distinguish REG_SZ from REG_EXPAND_SZ. }
  if RegGetValue(Hive, Key, 'Path', $10000006, Result, 0, 0) <> 0 then Result := 0;
end;

function EmptyPath(Param: String): String;
begin
  if RegValueExists(HKCU, EnvironmentKey, 'Path') and (UserPath = '') then
    Result := 'yes'
  else
    Result := 'no';
end;

function PathEntry(Entry: String; Expand: Boolean): String;
var
  Expanded: String;
  Size: Cardinal;
begin
  Entry := RemoveQuotes(Trim(Entry));
  { Expand only for comparison. Keep the original text in the registry. }
  if Expand and (Pos('%', Entry) > 0) then begin
    Size := ExpandEnvironmentStrings(Entry, '', 0);
    if Size > 0 then begin
      SetLength(Expanded, Size);
      if ExpandEnvironmentStrings(Entry, Expanded, Size) = Size then
        Entry := Copy(Expanded, 1, Size - 1);
    end;
  end;
  Result := RemoveBackslashUnlessRoot(Entry);
end;

function SameFolder(Entry, Folder: String): Boolean;
begin
  Result := CompareText(Entry, Folder) = 0;
  { An environment variable can use a short name for just part of the path. }
  if not Result and (Pos('~', Entry) > 0) and
    (CompareText(ExtractFileDrive(Entry), ExtractFileDrive(Folder)) = 0) then
    Result := CompareText(GetShortName(Entry), GetShortName(Folder)) = 0;
end;

function NeedsPath: Boolean;
var
  Folders: TArrayOfString;
  I: Integer;
  Expand: Boolean;
begin
  Result := False;
  Expand := PathType(HKCU, EnvironmentKey) = 2;
  Folders := StringSplit(UserPath, [';'], stAll);
  for I := 0 to GetArrayLength(Folders) - 1 do
    if SameFolder(PathEntry(Folders[I], Expand), ExpandConstant('{app}')) then Exit;
  Result := True;
end;

function FirstConflict(Path: String; Expand: Boolean): String;
var
  Folders, Names: TArrayOfString;
  Folder, Candidate: String;
  I, J: Integer;
begin
  Result := '';
  Folders := StringSplit(Path, [';'], stAll);
  Names := StringSplit('sb.exe;swiftbridge.exe;sb.cmd;swiftbridge.cmd;sb.bat;swiftbridge.bat;sb.com;swiftbridge.com', [';'], stAll);
  for I := 0 to GetArrayLength(Folders) - 1 do begin
    Folder := PathEntry(Folders[I], Expand);
    if SameFolder(Folder, ExpandConstant('{app}')) then Exit;
    if Pos(':\', Folder) <> 2 then Continue;
    for J := 0 to GetArrayLength(Names) - 1 do begin
      Candidate := AddBackslash(Folder) + Names[J];
      if FileExists(Candidate) then begin
        Result := Candidate;
        Exit;
      end;
    end;
  end;
end;

function UserConflict: String;
begin
  Result := FirstConflict(UserPath, PathType(HKCU, EnvironmentKey) = 2);
end;

function PathForSetup(Param: String): String;
begin
  Result := UserPath;
  if Result = '' then
    Result := ExpandConstant('{app}')
  else if UserConflict <> '' then
    Result := ExpandConstant('{app}') + ';' + Result
  else if Result[Length(Result)] = ';' then
    Result := Result + ExpandConstant('{app}') + ';'
  else
    Result := Result + ';' + ExpandConstant('{app}');
end;

procedure CurStepChanged(Step: TSetupStep);
var
  MachinePath: String;
begin
  if (Step <> ssPostInstall) or not WizardIsTaskSelected('addtopath') then Exit;
  { The machine PATH takes priority. Leave it and user-owned entries alone. }
  if RegQueryStringValue({#MachineHive}, '{#MachineKey}', 'Path', MachinePath) then
    Conflict := FirstConflict(MachinePath, PathType({#MachineHive}, '{#MachineKey}') = 2);
  if Conflict = '' then Conflict := UserConflict;
  if Conflict <> '' then Log('Earlier PATH command takes priority: ' + Conflict);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Folder, Path, WasEmpty: String;
  Folders: TArrayOfString;
  I, J: Integer;
  Kind: Cardinal;
  Saved: Boolean;
begin
  if Step <> usUninstall then Exit;
  if not RegQueryStringValue(HKCU, StateKey, 'AddedPath', Folder) then Exit;
  if CompareText(Folder, ExpandConstant('{app}')) <> 0 then Exit;

  { Read the current PATH so changes made after installation survive. }
  if not RegQueryStringValue(HKCU, EnvironmentKey, 'Path', Path) then Exit;
  Folders := StringSplit(Path, [';'], stAll);
  for I := GetArrayLength(Folders) - 1 downto 0 do begin
    if CompareText(Folders[I], Folder) <> 0 then Continue;
    for J := I to GetArrayLength(Folders) - 2 do
      Folders[J] := Folders[J + 1];
    SetArrayLength(Folders, GetArrayLength(Folders) - 1);
    Path := StringJoin(';', Folders);
    Kind := PathType(HKCU, EnvironmentKey);
    if Kind = 0 then Exit;
    RegQueryStringValue(HKCU, StateKey, 'EmptyPath', WasEmpty);
    if (Path = '') and (WasEmpty <> 'yes') then
      Saved := RegDeleteValue(HKCU, EnvironmentKey, 'Path')
    else if Kind = 1 then
      Saved := RegWriteStringValue(HKCU, EnvironmentKey, 'Path', Path)
    else
      Saved := RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', Path);
    if not Saved then
      SuppressibleMsgBox('Remove ' + Folder + ' from your PATH manually.', mbError, MB_OK, IDOK);
    Exit;
  end;
end;
