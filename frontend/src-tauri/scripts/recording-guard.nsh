; Run before Tauri's built-in running-app check. Never request termination.
; The in-app updater starts NSIS just before exiting. Give it time to finish.
!macro GraphiteRequireClosed
  Push $R9
  Push $0
  Push $1
  StrCpy $1 0
  ${If} $UpdateMode == 1
    StrCpy $1 20
  ${EndIf}
  graphite_check:
    nsExec::ExecToStack /TIMEOUT=10000 `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "if ([System.Diagnostics.Process]::GetProcessesByName('graphite').Length -gt 0) { exit 1 } else { exit 0 }"`
    Pop $0
    Pop $R9
    ${If} $0 != 0
      ${If} $1 > 0
        IntOp $1 $1 - 1
        Sleep 500
        Goto graphite_check
      ${EndIf}
      MessageBox MB_OK|MB_ICONEXCLAMATION "Finish saving your meeting and quit Graphite before continuing." /SD IDOK
      SetErrorLevel 32
      Abort
    ${EndIf}
  Pop $1
  Pop $0
  Pop $R9
!macroend
!macro NSIS_HOOK_PREINSTALL
  !insertmacro GraphiteRequireClosed
!macroend
!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro GraphiteRequireClosed
!macroend
