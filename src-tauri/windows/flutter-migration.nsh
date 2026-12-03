; Flutter -> Rust migration (LastWave 3.0.0+).
; LastWave Desktop 2.x (Flutter) was installed by Inno Setup with this AppId. Its in-app updater
; downloads this setup.exe from the same GitHub repo and quits; here we silently remove the old
; program files and its Start-menu/desktop shortcuts so users don't end up with two "LastWave"s.
; User data (%APPDATA%\Clash-Projects\LastWave) is shared with this build and Inno's uninstaller
; never touches it (installer.iss has no [UninstallDelete]).
!define LW_FLUTTER_UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\{E8B4F6A2-7C3D-4A1E-9F5B-2D6A8C4E1A3B5}_is1"

!macro NSIS_HOOK_PREINSTALL
  ReadRegStr $0 HKCU "${LW_FLUTTER_UNINSTALL_KEY}" "UninstallString"
  ${If} $0 == ""
    ; All-users Flutter install: Inno's uninstaller asks for elevation itself.
    ReadRegStr $0 HKLM "${LW_FLUTTER_UNINSTALL_KEY}" "UninstallString"
  ${EndIf}
  ${If} $0 != ""
    DetailPrint "Removing the previous LastWave (Flutter) installation..."
    ; The old app normally quit already (its updater exits after launching us); make sure, or its
    ; files stay locked and the uninstall leaves them behind.
    nsExec::Exec 'taskkill /F /IM lastwave_desktop.exe'
    Pop $1
    ExecWait '$0 /VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
  ${EndIf}
!macroend
