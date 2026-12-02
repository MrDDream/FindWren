; Hooks de l'installeur NSIS de FindWren : inscription du service Windows qui indexe les volumes.
; L'installation se fait pour toute la machine (droits administrateur demandés une seule fois) ;
; ensuite, l'interface se lance sans invite UAC.

; Arrêt du service, même s'il ne répond plus : il est d'abord désactivé (sinon le gestionnaire de
; services le relancerait aussitôt avec l'ancien exécutable), puis son processus est terminé.
; `findwren-service install` le remet en démarrage automatique après la copie des fichiers.
!macro FINDWREN_STOP_SERVICE
  nsExec::ExecToLog 'sc.exe config FindWren start= disabled'
  nsExec::ExecToLog 'sc.exe stop FindWren'
  Sleep 1500
  nsExec::ExecToLog 'taskkill.exe /F /IM findwren-service.exe'
  Sleep 500
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; Mise à jour : le service doit être arrêté pour que son exécutable puisse être remplacé.
  !insertmacro FINDWREN_STOP_SERVICE
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Anciennes versions : FindWren démarrait par une tâche planifiée « avec les privilèges les plus élevés ».
  nsExec::ExecToLog 'schtasks.exe /Delete /F /TN FindWren'
  nsExec::ExecToLog '"$INSTDIR\findwren-service.exe" install'
  nsExec::ExecToLog '"$INSTDIR\findwren-service.exe" start'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro FINDWREN_STOP_SERVICE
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
