Unicode true

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef ARCH
  !define ARCH "x64"
!endif
!ifndef SOURCE_EXE
  !error "SOURCE_EXE must be defined"
!endif
!ifndef OUTFILE
  !error "OUTFILE must be defined"
!endif
!ifndef ICON
  !define ICON "assets\icon.ico"
!endif

!include "MUI2.nsh"

Name "EdgeTerm ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\EdgeTerm"
InstallDirRegKey HKCU "Software\EdgeTerm" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "EdgeTerm ${VERSION} (${ARCH})"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  File /oname=EdgeTerm.exe "${SOURCE_EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$DESKTOP\EdgeTerm.lnk" "$INSTDIR\EdgeTerm.exe"
  CreateDirectory "$SMPROGRAMS\EdgeTerm"
  CreateShortcut "$SMPROGRAMS\EdgeTerm\EdgeTerm.lnk" "$INSTDIR\EdgeTerm.exe"
  CreateShortcut "$SMPROGRAMS\EdgeTerm\Uninstall EdgeTerm.lnk" "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "Software\EdgeTerm" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\EdgeTerm" "DisplayName" "EdgeTerm"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\EdgeTerm" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\EdgeTerm" "Publisher" "EdgeTerm contributors"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\EdgeTerm" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\EdgeTerm" "DisplayIcon" "$INSTDIR\EdgeTerm.exe"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\EdgeTerm" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\EdgeTerm" "NoRepair" 1
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  Delete "$DESKTOP\EdgeTerm.lnk"
  Delete "$SMPROGRAMS\EdgeTerm\EdgeTerm.lnk"
  Delete "$SMPROGRAMS\EdgeTerm\Uninstall EdgeTerm.lnk"
  RMDir "$SMPROGRAMS\EdgeTerm"
  Delete "$INSTDIR\EdgeTerm.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\EdgeTerm"
  DeleteRegKey HKCU "Software\EdgeTerm"
SectionEnd
