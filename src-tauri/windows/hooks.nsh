; Awan Drive mounts through WinFsp. If it is not installed yet, install the copy that ships
; with this installer. WinFsp needs administrator rights, so Windows asks for them here.
!macro NSIS_HOOK_POSTINSTALL
  IfFileExists "$PROGRAMFILES32\WinFsp\bin\winfsp-x64.dll" awan_winfsp_done 0
  IfFileExists "$PROGRAMFILES32\WinFsp\bin\winfsp-a64.dll" awan_winfsp_done 0
    DetailPrint "Installing WinFsp (needed to show drives in Explorer)..."
    ExecWait 'msiexec /i "$INSTDIR\winfsp.msi" /passive /norestart' $0
    DetailPrint "WinFsp installer finished with code $0"
  awan_winfsp_done:
!macroend
