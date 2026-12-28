; SeeYouMail (思邮) NSIS Installer Script
!include "MUI2.nsh"

Name "SeeYouMail 思邮"
OutFile "..\output\SeeYouMail-1.0.0-windows-x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\SeeYouMail"
RequestExecutionLevel user
Unicode True

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "MainSection" SEC01
  SetOutPath "$INSTDIR"
  File "..\..\target\release\seeyoumail-daemon.exe"
  File "..\..\target\release\seeyoumail-ui.exe"
  File "..\..\assets\icons\seeyoumail.ico"
  File "..\..\LICENSE"
  File "..\..\NOTICE"
  CreateShortcut "$DESKTOP\SeeYouMail 思邮.lnk" "$INSTDIR\seeyoumail-ui.exe" "" "$INSTDIR\seeyoumail.ico"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "SeeYouMail" '"$INSTDIR\seeyoumail-daemon.exe" --silent'
  WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Uninstall"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "SeeYouMail"
  Delete "$DESKTOP\SeeYouMail 思邮.lnk"
  RMDir /r "$INSTDIR"
SectionEnd
