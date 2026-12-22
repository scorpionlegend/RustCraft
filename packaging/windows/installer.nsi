!ifndef VERSION
  !define VERSION "1.0.0"
!endif
!ifndef SourceRoot
  !define SourceRoot "..\.."
!endif

Name "RustCraft"
OutFile "${SourceRoot}\RustCraft_${VERSION}_x64-setup.exe"
InstallDir "$LOCALAPPDATA\RustCraft"
RequestExecutionLevel user
Unicode true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "RustCraft" SEC01
  SetOutPath "$INSTDIR"
  File "${SourceRoot}\target\release\rustcraft.exe"

  CreateShortcut "$DESKTOP\RustCraft.lnk" "$INSTDIR\rustcraft.exe"
  CreateDirectory "$SMPROGRAMS\RustCraft"
  CreateShortcut "$SMPROGRAMS\RustCraft\RustCraft.lnk" "$INSTDIR\rustcraft.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\RustCraft\Uninstall.lnk" "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCraft" "DisplayName" "RustCraft"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCraft" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCraft" "Publisher" "RustCraft"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCraft" "DisplayIcon" "$INSTDIR\rustcraft.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCraft" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCraft" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCraft" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\rustcraft.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$DESKTOP\RustCraft.lnk"
  Delete "$SMPROGRAMS\RustCraft\RustCraft.lnk"
  Delete "$SMPROGRAMS\RustCraft\Uninstall.lnk"
  RMDir "$SMPROGRAMS\RustCraft"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCraft"
SectionEnd
