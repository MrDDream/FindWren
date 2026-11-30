; Hooks de l'installeur NSIS de FindWren : inscription du service Windows qui indexe les volumes.
; L'installation se fait pour toute la machine (droits administrateur demandés une seule fois) ;
; ensuite, l'interface se lance sans invite UAC.

!macro NSIS_HOOK_PREINSTALL
  ; Mise à jour : le service doit être arrêté pour que son exécutable puisse être remplacé.
  nsExec::ExecToLog 'sc.exe stop FindWren'
  Sleep 1500
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Anciennes versions : FindWren démarrait par une tâche planifiée « avec les privilèges les plus élevés ».
  nsExec::ExecToLog 'schtasks.exe /Delete /F /TN FindWren'
  nsExec::ExecToLog '"$INSTDIR\findwren-service.exe" install'
  nsExec::ExecToLog '"$INSTDIR\findwren-service.exe" start'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog '"$INSTDIR\findwren-service.exe" uninstall'
  nsExec::ExecToLog 'schtasks.exe /Delete /F /TN FindWren'
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FindWren"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; « Supprimer les données de l'application » coché : l'index du service part aussi.
  ${If} $DeleteAppDataCheckboxState = 1
    RMDir /r "$COMMONAPPDATA\FindWren"
  ${EndIf}
!macroend
