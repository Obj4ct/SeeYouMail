; SeeYouMail思邮 NSIS Installer Script (用户版本)
!include "MUI2.nsh"

!define APP_NAME "SeeYouMail思邮"
!define APP_VERSION "1.0.0"
!define APP_EXE "seeyoumail-ui.exe"
!define DAEMON_EXE "seeyoumail-daemon.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\SeeYouMail"

Name "${APP_NAME}"
OutFile "..\output\SeeYouMail思邮-${APP_VERSION}-windows-x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\SeeYouMail"
InstallDirRegKey HKCU "Software\SeeYouMail" "InstallDir"
RequestExecutionLevel user
Unicode True

!define MUI_ICON "..\..\assets\icons\seeyoumail.ico"
!define MUI_UNICON "..\..\assets\icons\seeyoumail.ico"
!define MUI_ABORTWARNING

; 安装完成页：明确唯一启动入口，默认勾选立即启动
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "立即启动 ${APP_NAME}"
!define MUI_FINISHPAGE_TEXT "${APP_NAME} 已安装完成！$\r$\n$\r$\n日常使用只需打开桌面或开始菜单中的「${APP_NAME}」图标即可，后台同步组件会自动随软件运行，无需手动启动其他程序。"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"

Section "${APP_NAME}" SEC01
  SetOutPath "$INSTDIR"
  ; 若旧版正在运行，先安静结束以便覆盖
  nsExec::ExecToStack 'taskkill /F /IM ${APP_EXE}'
  nsExec::ExecToStack 'taskkill /F /IM ${DAEMON_EXE}'
  Sleep 300

  File "..\..\target\release\${APP_EXE}"
  File "..\..\target\release\${DAEMON_EXE}"
  File "/oname=icon.ico" "..\..\assets\icons\seeyoumail.ico"
  File "..\..\LICENSE"
  File "..\..\NOTICE"

  ; 隐藏后台同步组件，避免用户在安装目录中看到两个 exe 产生二选一困惑
  SetFileAttributes "$INSTDIR\${DAEMON_EXE}" HIDDEN

  ; 桌面与开始菜单只创建一个明确入口
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\icon.ico" 0 "" "" "${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\icon.ico" 0 "" "" "${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\icon.ico"

  ; 记录安装信息与控制面板卸载项
  WriteRegStr HKCU "Software\SeeYouMail" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1

  ; 后台静默开机自启（仅托盘常驻，不弹出多余窗口）
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "SeeYouMail" '"$INSTDIR\${DAEMON_EXE}" --silent'

  WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Uninstall"
  nsExec::ExecToStack 'taskkill /F /IM ${APP_EXE}'
  nsExec::ExecToStack 'taskkill /F /IM ${DAEMON_EXE}'
  Sleep 300

  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "SeeYouMail"
  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\SeeYouMail"

  Delete "$DESKTOP\${APP_NAME}.lnk"
  RMDir /r "$SMPROGRAMS\${APP_NAME}"

  SetFileAttributes "$INSTDIR\${DAEMON_EXE}" NORMAL
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\${DAEMON_EXE}"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
