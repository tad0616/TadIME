; TadIME 安裝程式。在專案資料夾執行：
;   makensis -DVERSION=0.4.1 installer/TadIME.nsi
; 安裝在使用者自己的資料夾，不需要系統管理員權限。
Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "WinVer.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !error "請指定版本，例如 -DVERSION=0.4.1"
!endif
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\TadIME"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define RUN_APPROVED_KEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
!define WEBVIEW2 "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

Name "TadIME 語音輸入"
OutFile "..\TadIME-Setup-${VERSION}.exe"
InstallDir "$LOCALAPPDATA\Programs\TadIME"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1028 "ProductName" "TadIME"
VIAddVersionKey /LANG=1028 "FileDescription" "TadIME 語音輸入 安裝程式"
VIAddVersionKey /LANG=1028 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1028 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1028 "LegalCopyright" "Tad"

!define MUI_ICON "..\src-tauri\icons\icon.ico"
!define MUI_UNICON "..\src-tauri\icons\icon.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "安裝 TadIME ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "TadIME 可以把你說的話變成文字、修正選錯的同音字，也能用說的修改文章。$\r$\n$\r$\n學校或公務電腦請先確認可以安裝這個軟體。$\r$\n$\r$\n只會安裝給目前登入的使用者，不需要系統管理員權限。已經安裝過的話，會直接更新，設定都會保留。"
!define MUI_FINISHPAGE_TITLE "安裝完成"
!define MUI_FINISHPAGE_TEXT "第一次使用要先申請 Gemini API 金鑰，或改用本機 Breeze。步驟都在使用說明裡。"
!define MUI_FINISHPAGE_RUN "$INSTDIR\TadIME.exe"
!define MUI_FINISHPAGE_RUN_TEXT "啟動 TadIME"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\使用說明.html"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "打開使用說明"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "TradChinese"

; 請執行中的 TadIME 結束，並等到檔案可以覆蓋。
; 用「能不能刪除」判斷，因為執行中的程式檔刪不掉。
!macro CloseTadIME
  ${If} ${FileExists} "$INSTDIR\TadIME.exe"
    DetailPrint "結束執行中的 TadIME…"
    ExecWait '"$INSTDIR\TadIME.exe" --quit'
    StrCpy $0 0
    ${Do}
      Delete "$INSTDIR\TadIME.exe"
      Delete "$INSTDIR\engine\breeze-engine.exe"
      ${IfNot} ${FileExists} "$INSTDIR\TadIME.exe"
      ${AndIfNot} ${FileExists} "$INSTDIR\engine\breeze-engine.exe"
        ${ExitDo}
      ${EndIf}
      Sleep 300
      IntOp $0 $0 + 1
      ${If} $0 > 30
        MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "TadIME 還在執行。請在右下角的 TadIME 圖示上按右鍵，選「結束」，再按「重試」。" /SD IDCANCEL IDRETRY +2
        Abort "TadIME 還在執行，已停止。"
        StrCpy $0 0
      ${EndIf}
    ${Loop}
  ${EndIf}
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "TadIME 需要 64 位元的 Windows 10 或 11。" /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Section "TadIME"
  SetShellVarContext current
  !insertmacro CloseTadIME

  SetOutPath "$INSTDIR"
  File "..\app\TadIME.exe"
  File "..\app\WebView2Loader.dll"
  File "..\app\使用說明.html"
  SetOutPath "$INSTDIR\engine"
  File "..\app\engine\breeze-engine.exe"
  File "..\app\engine\LICENSES.txt"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\TadIME"
  CreateShortcut "$SMPROGRAMS\TadIME\TadIME 語音輸入.lnk" "$INSTDIR\TadIME.exe"
  CreateShortcut "$SMPROGRAMS\TadIME\TadIME 使用說明.lnk" "$INSTDIR\使用說明.html"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "TadIME 語音輸入"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Tad"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\TadIME.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"

  ; Windows 11 內建 WebView2；少數舊的 Windows 10 沒有
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${WEBVIEW2}" "pv"
  ReadRegStr $1 HKCU "Software\Microsoft\EdgeUpdate\Clients\${WEBVIEW2}" "pv"
  ${If} "$0$1" == ""
    MessageBox MB_YESNO|MB_ICONINFORMATION "這台電腦可能沒有 Microsoft Edge WebView2，沒有它 TadIME 打不開。要到微軟網站下載嗎？" /SD IDNO IDNO +2
    ExecShell "open" "https://developer.microsoft.com/microsoft-edge/webview2/"
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  !insertmacro CloseTadIME

  Delete "$INSTDIR\WebView2Loader.dll"
  Delete "$INSTDIR\使用說明.html"
  Delete "$INSTDIR\engine\LICENSES.txt"
  RMDir "$INSTDIR\engine"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\TadIME\TadIME 語音輸入.lnk"
  Delete "$SMPROGRAMS\TadIME\TadIME 使用說明.lnk"
  RMDir "$SMPROGRAMS\TadIME"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegValue HKCU "${RUN_KEY}" "TadIME"
  DeleteRegValue HKCU "${RUN_APPROVED_KEY}" "TadIME"

  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "要一併刪除這台電腦上的設定、常用詞、Gemini 金鑰和本機模型嗎？$\r$\n$\r$\n之後還會再安裝的話，請選「否」。" /SD IDNO IDNO keep
    RMDir /r "$APPDATA\tw.tad.tadime"
    RMDir /r "$LOCALAPPDATA\tw.tad.tadime"
    nsExec::Exec 'cmdkey /delete:gemini-api-key.TadIME'
    Pop $0
  keep:
SectionEnd
