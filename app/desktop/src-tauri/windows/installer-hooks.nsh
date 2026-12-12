; ShellX Cut NSIS update/install handoff.
;
; The app-side updater stops and reaps the exact child it owns. This hook is a
; second, installer-owned guard for manual installs and abnormal stale-engine
; cases: only cutd.exe whose executable path is exactly $INSTDIR\cutd.exe is
; terminated. If PowerShell cannot prove the path is quiet, installation aborts
; before NSIS can offer an unsafe skip-write path and record a mixed version.

; Resolve the helper at include time. NSIS embeds it in the signed installer.
!define SHELLX_CUT_UI_PRUNE_SOURCE "${__FILEDIR__}\ui-dist-prune.ps1"
!define SHELLX_CUT_OBSOLETE_PRUNE_SOURCE "${__FILEDIR__}\obsolete-owned-resources-prune.ps1"
!define SHELLX_CUT_UNINSTALL_CLEANUP_SOURCE "${__FILEDIR__}\uninstall-owned-files.ps1"

; The uninstaller's first page says what goes and what stays. This file is
; included before the generated pages, so MUI uses this text on that page.
!define MUI_UNCONFIRMPAGE_TEXT_TOP "Removes ShellX Cut and the tools it downloaded (FFmpeg, captions). Your projects, Library, recordings and the Microsoft Visual C++ runtime stay. Tick the box below to also delete its settings and project list."

; The per-user folder name for the silent fallback. This file is included BEFORE
; the generated script defines PRODUCTNAME (generated installer.nsi: include at
; line 32, PRODUCTNAME at line 37), so ${PRODUCTNAME} cannot be used by the
; section below. It is the productName of tauri.conf.json (a source test pins it).
!ifndef SHELLX_CUT_FALLBACK_DIRNAME
  !define SHELLX_CUT_FALLBACK_DIRNAME "ShellX Cut"
!endif

; Owner check of the install folder BEFORE the generated installer's first
; SetOutPath (which creates a missing $INSTDIR). This hidden section is the
; first section of the script because this file is included before the
; generated sections; NSIS runs sections in definition order. A silent install
; takes $INSTDIR from HKCU\Software\shellx\ShellX Cut, which can still name an
; old folder that another account owns. The owner rule of the post-install
; cleanup (ui-dist-prune.ps1 -RootOwnerOnly) decides, for an existing folder and
; for a missing one (then its nearest existing ancestor): a silent install falls
; back to the normal per-user folder (checked by the same rule); a person at the
; installer window is told. Any other failure refuses with exit 1 and nothing
; written. NSIS_HOOK_PREINSTALL below checks again right before the package
; writes, so the guarantee does not depend on this section's position.
; Nothing here calls SetOutPath: the generated SetOutPath $INSTDIR that follows
; picks up the final $INSTDIR, and PREINSTALL verifies $OUTDIR equals it.
Section "-ShellXCutInstallRootCheck"
  InitPluginsDir
  File "/oname=$PLUGINSDIR\shellx-cut-ui-prune.ps1" "${SHELLX_CUT_UI_PRUNE_SOURCE}"
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", t "$INSTDIR") i .r0'
  StrCmp $0 "1" +3
  StrCpy $1 "Could not hand the install folder to the owner check."
  Goto shellx_cut_early_refuse
  nsExec::ExecToStack 'powershell.exe -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "$PLUGINSDIR\shellx-cut-ui-prune.ps1" -RootOwnerOnly'
  Pop $0
  Pop $1
  StrCmp $0 "0" shellx_cut_early_ok
  StrCpy $2 $1 18
  StrCmp $2 "CUT_FOREIGN_OWNER:" 0 shellx_cut_early_refuse
  IfSilent 0 shellx_cut_early_refuse
  DetailPrint "The install folder $INSTDIR belongs to another account; using $LOCALAPPDATA\${SHELLX_CUT_FALLBACK_DIRNAME}."
  ClearErrors
  FileOpen $3 "$TEMP\ShellX-Cut-installer.log" a
  IfErrors +3
  FileWrite $3 "ShellX Cut installer: $INSTDIR belongs to another account, installing into $LOCALAPPDATA\${SHELLX_CUT_FALLBACK_DIRNAME} instead.$\r$\n"
  FileClose $3
  StrCpy $INSTDIR "$LOCALAPPDATA\${SHELLX_CUT_FALLBACK_DIRNAME}"
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", t "$INSTDIR") i .r0'
  StrCmp $0 "1" +3
  StrCpy $1 "Could not hand the fallback install folder to the owner check."
  Goto shellx_cut_early_refuse
  nsExec::ExecToStack 'powershell.exe -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "$PLUGINSDIR\shellx-cut-ui-prune.ps1" -RootOwnerOnly'
  Pop $0
  Pop $1
  StrCmp $0 "0" shellx_cut_early_ok
shellx_cut_early_refuse:
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", p 0) i .r4'
  ClearErrors
  FileOpen $3 "$TEMP\ShellX-Cut-installer.log" a
  IfErrors +3
  FileWrite $3 "ShellX Cut installer: the install folder $INSTDIR cannot be used, no files were written: $1$\r$\n"
  FileClose $3
  IfSilent shellx_cut_early_abort
  MessageBox MB_OK|MB_ICONSTOP "The install folder belongs to another account (an administrator) or cannot be checked. No files were written. Install in a folder you own, such as the default folder, or give your account ownership of this folder, then try again."
shellx_cut_early_abort:
  SetErrorLevel 1
  Abort
shellx_cut_early_ok:
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", p 0) i .r4'
SectionEnd

!macro NSIS_HOOK_PREINSTALL
  ; Tauri's generated default finalizer signs the temporary uninstaller. Add a
  ; later, verification-only finalizer with an enforced zero exit so a failed
  ; signature verification aborts NSIS without a copied template or a second
  ; provider signing request. The generated template defines this command
  ; before it expands this macro; unsigned builds keep it empty.
  !if "${UNINSTALLERSIGNCOMMAND}" != ""
    !uninstfinalize '${UNINSTALLERSIGNCOMMAND} --verify-only' = 0
  !endif
  ; The generated SetOutPath $INSTDIR ran just before this hook: the output
  ; directory must be the install folder the early check approved, otherwise
  ; (a failed SetOutPath keeps the previous directory) nothing may be written.
  StrCmp $OUTDIR $INSTDIR 0 shellx_cut_root_owner_refuse_outdir
  ; Check the folder again right before the first package write. The folder may
  ; have changed since the early section (or the early section did not run
  ; first); no fallback here, the folder is final.
  InitPluginsDir
  File "/oname=$PLUGINSDIR\shellx-cut-ui-prune.ps1" "${SHELLX_CUT_UI_PRUNE_SOURCE}"
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", t "$INSTDIR") i .r0'
  StrCmp $0 "1" +3
  StrCpy $1 "Could not hand the install folder to the owner check."
  Goto shellx_cut_root_owner_refuse
  nsExec::ExecToStack 'powershell.exe -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "$PLUGINSDIR\shellx-cut-ui-prune.ps1" -RootOwnerOnly'
  Pop $0
  Pop $1
  StrCmp $0 "0" shellx_cut_root_owner_ok
  Goto shellx_cut_root_owner_refuse
shellx_cut_root_owner_refuse_outdir:
  StrCpy $1 "The output folder $OUTDIR is not the install folder $INSTDIR."
shellx_cut_root_owner_refuse:
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", p 0) i .r4'
  ClearErrors
  FileOpen $3 "$TEMP\ShellX-Cut-installer.log" a
  IfErrors +3
  FileWrite $3 "ShellX Cut installer: the install folder $INSTDIR cannot be used, no files were written: $1$\r$\n"
  FileClose $3
  IfSilent shellx_cut_root_owner_abort
  MessageBox MB_OK|MB_ICONSTOP "The install folder belongs to another account (an administrator) or cannot be checked. No files were written. Install in a folder you own, such as the default folder, or give your account ownership of this folder, then try again."
shellx_cut_root_owner_abort:
  SetErrorLevel 1
  Abort
shellx_cut_root_owner_ok:
  ; The folder is handed to the engine stop through the environment (not
  ; spliced into the PowerShell text): a path may contain an apostrophe.
  nsExec::ExecToStack 'powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "& { if (-not $$env:SHELLX_CUT_INSTALL_ROOT) { exit 43 }; $$target = [IO.Path]::GetFullPath([IO.Path]::Combine($$env:SHELLX_CUT_INSTALL_ROOT, $\'cutd.exe$\')); $$owned = @(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object { $$_.Name -and $$_.Name.Equals($\'cutd.exe$\', [StringComparison]::OrdinalIgnoreCase) -and $$_.ExecutablePath -and [IO.Path]::GetFullPath($$_.ExecutablePath).Equals($$target, [StringComparison]::OrdinalIgnoreCase) }); foreach ($$process in $$owned) { Stop-Process -Id $$process.ProcessId -Force -ErrorAction Stop }; if ($$owned.Count -gt 0) { Start-Sleep -Milliseconds 500 }; $$remaining = @(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object { $$_.Name -and $$_.Name.Equals($\'cutd.exe$\', [StringComparison]::OrdinalIgnoreCase) -and $$_.ExecutablePath -and [IO.Path]::GetFullPath($$_.ExecutablePath).Equals($$target, [StringComparison]::OrdinalIgnoreCase) }); if ($$remaining.Count -ne 0) { exit 42 } }"'
  Pop $0
  Pop $1
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", p 0) i .r4'
  StrCmp $0 "0" shellx_cut_engine_quiet
  IfSilent +2
  MessageBox MB_OK|MB_ICONSTOP "ShellX Cut could not stop its background engine. Close ShellX Cut and try the installer again. No files were replaced."
  SetErrorLevel 1
  Abort
shellx_cut_engine_quiet:
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; This runs after the generated running-app check and all package writes.
  ; The new UI identity sidecar lists the exact packaged file hashes, so only
  ; old-only files are pruned. A cancelled install never reaches this hook.
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", t "$INSTDIR") i .r0'
  StrCpy $1 "Could not set the install folder for cleanup."
  StrCmp $0 "0" shellx_cut_ui_prune_failed
  InitPluginsDir
  File "/oname=$PLUGINSDIR\shellx-cut-ui-prune.ps1" "${SHELLX_CUT_UI_PRUNE_SOURCE}"
  nsExec::ExecToStack 'powershell.exe -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "$PLUGINSDIR\shellx-cut-ui-prune.ps1"'
  Pop $0
  Pop $1
  DetailPrint $1
  StrCmp $0 "0" shellx_cut_ui_prune_succeeded
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", p 0) i .r4'
  Goto shellx_cut_ui_prune_failed
shellx_cut_ui_prune_succeeded:
  File "/oname=$PLUGINSDIR\shellx-cut-obsolete-prune.ps1" "${SHELLX_CUT_OBSOLETE_PRUNE_SOURCE}"
  nsExec::ExecToStack 'powershell.exe -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "$PLUGINSDIR\shellx-cut-obsolete-prune.ps1"'
  Pop $0
  Pop $1
  DetailPrint $1
  System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", p 0) i .r4'
  StrCmp $0 "0" shellx_cut_ui_prune_done
shellx_cut_ui_prune_failed:
  DetailPrint "ShellX Cut installer resource cleanup failed: $1"
  ; Standard NSIS builds do not persist DetailPrint in silent installs.
  ClearErrors
  FileOpen $3 "$TEMP\ShellX-Cut-installer.log" a
  IfErrors +3
  FileWrite $3 "ShellX Cut installer resource cleanup failed: $1$\r$\n"
  FileClose $3
  StrCpy $2 $1 18
  StrCmp $2 "CUT_FOREIGN_OWNER:" 0 shellx_cut_ui_prune_other
  IfSilent shellx_cut_ui_prune_abort
  MessageBox MB_OK|MB_ICONSTOP "The install folder belongs to another account (an administrator). Install in a folder you own, such as the default folder, or give your account ownership of this folder, then try again."
  Goto shellx_cut_ui_prune_abort
shellx_cut_ui_prune_other:
  IfSilent shellx_cut_ui_prune_abort
  MessageBox MB_OK|MB_ICONSTOP "ShellX Cut could not finish its installer resource cleanup. Check the installer details or ShellX-Cut-installer.log in your temporary folder for the reason, then try again."
shellx_cut_ui_prune_abort:
  SetErrorLevel 1
  Abort
shellx_cut_ui_prune_done:
!macroend

; Uninstall: remove what the app itself created.
;
; Besides the packaged files (which the generated uninstaller already deletes)
; the app writes downloads and run files into its folder: the video tools
; (tools), the captions Python and its environment and cache
; (perception\python, perception\.venv, perception\uv-cache), speech models,
; the premium background-removal environment and model, the work folder,
; engine.addr, tools-doctor.json and the engine logs in %LOCALAPPDATA%\ShellX Cut.
; Older versions wrote shellx-cut-engine.log to the temporary folder.
; uninstall-owned-files.ps1 lists them and removes them; with "Delete the application data" ticked it also removes the
; settings, the project list, the remembered export folder, local import/relink choices, and local connection policy.
; Projects, Library copies and recordings stay, and so does Microsoft's Visual C++ runtime: it belongs to Windows.
; The script is embedded and called by path: an inline -Command longer than
; NSIS's 1,024-character string limit is cut off and never runs.
;
; An update (the updater, or the installer run over an existing install) never
; runs this uninstaller, so downloaded tools survive updates without a new
; download. Only an explicit uninstall, including "uninstall before installing",
; reaches this hook; the /UPDATE guard is a second safeguard.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    SetDetailsView show
    InitPluginsDir
    File "/oname=$PLUGINSDIR\shellx-cut-uninstall-cleanup.ps1" "${SHELLX_CUT_UNINSTALL_CLEANUP_SOURCE}"
    System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", t "$INSTDIR") i .r0'
    System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_DELETE_APP_DATA", t "$DeleteAppDataCheckboxState") i .r0'
    nsExec::ExecToLog 'powershell.exe -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "$PLUGINSDIR\shellx-cut-uninstall-cleanup.ps1"'
    Pop $0
    StrCmp $0 "0" +2
    DetailPrint "ShellX Cut could not finish removing its downloaded files (code $0). The folders listed above can be deleted by hand."
    System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_INSTALL_ROOT", p 0) i .r2'
    System::Call 'Kernel32::SetEnvironmentVariable(t "SHELLX_CUT_DELETE_APP_DATA", p 0) i .r2'
    ; Remove the now-empty folders; RMDir without /r never deletes content.
    RMDir "$INSTDIR\perception\judge\adapters"
    RMDir "$INSTDIR\perception\judge"
    RMDir "$INSTDIR\perception"
    RMDir "$INSTDIR\matte"
    RMDir "$INSTDIR"
    RMDir "$LOCALAPPDATA\ShellX Cut\perception"
    RMDir "$LOCALAPPDATA\ShellX Cut\matte"
    RMDir "$LOCALAPPDATA\ShellX Cut"
  ${EndIf}
!macroend
