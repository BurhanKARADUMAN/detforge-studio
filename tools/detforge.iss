; Inno Setup. Compile after tools/package_win.py:  ISCC tools\detforge.iss
; Not signed, not published.
#define AppVer "1.0.1"
[Setup]
AppName=DetForge Studio
AppVersion={#AppVer}
DefaultDirName={autopf}\DetForge Studio
DefaultGroupName=DetForge Studio
OutputDir=..\dist
OutputBaseFilename=DetForge-Studio-{#AppVer}-setup
Compression=lzma2
SolidCompression=yes
PrivilegesRequired=lowest
[Files]
Source: "..\dist\DetForge-Studio-{#AppVer}\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs
[Icons]
Name: "{group}\DetForge Studio"; Filename: "{app}\DetForge-Studio.bat"; WorkingDir: "{app}"
