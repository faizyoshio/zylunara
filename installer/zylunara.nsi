; Zylunara installer (Phase 8) — NSIS, per-user only, no admin anywhere.
;
; Layout (fixed on purpose, see docs/RELEASING.md and the Phase 8 plan):
;   Program   %LocalAppData%\Programs\Zylunara
;   Settings  %APPDATA%\Zylunara\settings.toml   (created by the shell)
;   Logs      %LocalAppData%\Zylunara\logs\install.log
;   Update    %LocalAppData%\Zylunara\update     (staging/backup, updater)
;   Shortcut  %APPDATA%\Microsoft\Windows\Start Menu\Programs\Zylunara.lnk
;   ARP entry HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Zylunara
;   Autostart HKCU\Software\Microsoft\Windows\CurrentVersion\Run "Zylunara"
;             (opt-in checkbox, UNCHECKED by default on a fresh install)
;
; Nothing is written to Program Files, HKLM, services, or drivers. Ever.
; That is what makes "uninstall restores everything" actually true.
;
; Build: first assemble the payload (scripts\package.ps1), then
;   makensis installer\zylunara.nsi
; Payload dir / output can be overridden:
;   makensis /DPAYLOAD_DIR=C:\path\to\payload /DOUTFILE=C:\path\setup.exe installer\zylunara.nsi
; Relative paths in this script are relative to this script's folder
; (makensis default), so ..\dist\... is the repo-root dist folder.

Unicode True
ManifestDPIAware True
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUninstDetails show
BrandingText "Zylunara 0.20.0 - per-user, tanpa admin / no admin"

!define APPNAME "Zylunara"
!define VERSION "0.20.0"
!define PUBLISHER "Zylunara Project"
!define ARP_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Zylunara"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

!ifndef PAYLOAD_DIR
  !define PAYLOAD_DIR "..\dist\zylunara-${VERSION}-win64"
!endif
!ifndef OUTFILE
  !define OUTFILE "..\dist\zylunara-${VERSION}-setup.exe"
!endif

Name "${APPNAME} ${VERSION}"
OutFile "${OUTFILE}"
; Fixed per-user location; no directory page and no InstallDirRegKey, so the
; updater/uninstaller can rely on this layout. $LOCALAPPDATA is per-user.
InstallDir "$LOCALAPPDATA\Programs\Zylunara"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "nsDialogs.nsh"
!include "FileFunc.nsh"
!include "WinVer.nsh"
!include "x64.nsh"

Var AutostartCheckbox
Var AutostartState
Var PurgeCheckbox
Var PurgeState
Var StagingDir
Var BackupDir
Var UninstallLogPath
Var RemainsText

; ---------------------------------------------------------------------------
; Pages
; ---------------------------------------------------------------------------
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\zylunara.exe"
!define MUI_FINISHPAGE_RUN_NOTCHECKED

!insertmacro MUI_PAGE_WELCOME
Page custom OptionsPageCreate OptionsPageLeave
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

Page custom un.OptionsPageCreate un.OptionsPageLeave
!insertmacro MUI_UNPAGE_INSTFILES
Page custom un.FinalPageCreate

; Indonesian first (default), English second. The language picker is shown
; on install and uninstall; no registry value is stored for it, so it leaves
; nothing behind.
!insertmacro MUI_LANGUAGE "Indonesian"
!insertmacro MUI_LANGUAGE "English"

; ---------------------------------------------------------------------------
; Custom strings (Indonesian + English)
; ---------------------------------------------------------------------------
LangString OPT_TITLE ${LANG_INDONESIAN} "Pilihan pemasangan"
LangString OPT_TITLE ${LANG_ENGLISH} "Install options"
LangString OPT_SUBTITLE ${LANG_INDONESIAN} "Zylunara dipasang hanya untuk akun pengguna ini, tanpa admin."
LangString OPT_SUBTITLE ${LANG_ENGLISH} "Zylunara installs for this user account only, with no admin rights."
LangString AUTOSTART_CHECK ${LANG_INDONESIAN} "Mulai Zylunara saat sign-in"
LangString AUTOSTART_CHECK ${LANG_ENGLISH} "Start Zylunara when I sign in"
LangString AUTOSTART_EXPLAIN ${LANG_INDONESIAN} "Opsional dan tidak dicentang secara bawaan. Kalau dicentang, satu nilai ditambahkan ke HKCU Run (Zylunara = zylunara.exe --autostart). Bisa diubah kapan pun nanti di Pengaturan Zylunara; uninstall selalu menghapusnya."
LangString AUTOSTART_EXPLAIN ${LANG_ENGLISH} "Optional and unchecked by default. If checked, one value is added to the HKCU Run key (Zylunara = zylunara.exe --autostart). You can change this any time later in Zylunara Settings; uninstall always removes it."
LangString INSTALL_LOCATION ${LANG_INDONESIAN} "Lokasi program: %LocalAppData%\Programs\Zylunara$\r$\nPengaturan: %APPDATA%\Zylunara\settings.toml$\r$\nLog: %LocalAppData%\Zylunara\logs\install.log$\r$\nTidak ada yang ditulis ke Program Files atau HKLM."
LangString INSTALL_LOCATION ${LANG_ENGLISH} "Program location: %LocalAppData%\Programs\Zylunara$\r$\nSettings: %APPDATA%\Zylunara\settings.toml$\r$\nLog: %LocalAppData%\Zylunara\logs\install.log$\r$\nNothing is written to Program Files or HKLM."
LangString RUNNING_INSTALL ${LANG_INDONESIAN} "Zylunara (atau Berkas/Aplikasi Zylunara) masih berjalan, jadi berkas program tidak bisa diganti.$\r$\n$\r$\nTutup Zylunara dari menu Zylunara > Keluar, lalu klik Retry. Klik Cancel untuk membatalkan pemasangan; instalasi lama tidak diubah."
LangString RUNNING_INSTALL ${LANG_ENGLISH} "Zylunara (or Zylunara Files/Apps) is still running, so the program files cannot be replaced.$\r$\n$\r$\nQuit Zylunara from the Zylunara menu > Quit, then click Retry. Click Cancel to abort the install; the existing installation is left unchanged."
LangString INSTALL_FAILED ${LANG_INDONESIAN} "Pemasangan gagal di tengah jalan. Instalasi sebelumnya (kalau ada) tidak diubah. Detailnya ada di %LocalAppData%\Zylunara\logs\install.log."
LangString INSTALL_FAILED ${LANG_ENGLISH} "Installation failed partway through. The previous installation (if any) was left unchanged. Details are in %LocalAppData%\Zylunara\logs\install.log."
LangString UNOPT_TITLE ${LANG_INDONESIAN} "Pilihan uninstall"
LangString UNOPT_TITLE ${LANG_ENGLISH} "Uninstall options"
LangString UNOPT_SUBTITLE ${LANG_INDONESIAN} "Program, shortcut, autostart, dan entri uninstall selalu dihapus."
LangString UNOPT_SUBTITLE ${LANG_ENGLISH} "The program, shortcut, autostart entry, and uninstall entry are always removed."
LangString PURGE_CHECK ${LANG_INDONESIAN} "Hapus juga pengaturan, catatan, dan log Zylunara"
LangString PURGE_CHECK ${LANG_ENGLISH} "Also delete Zylunara settings, notes, and logs"
LangString PURGE_EXPLAIN ${LANG_INDONESIAN} "Tidak dicentang secara bawaan: pengaturan (%APPDATA%\Zylunara, termasuk catatan Catatan di dalamnya) dan log (%LocalAppData%\Zylunara\logs) tetap disimpan supaya pasang ulang gampang. Centang hanya kalau mau benar-benar bersih; catatan yang ikut terhapus tidak bisa dikembalikan."
LangString PURGE_EXPLAIN ${LANG_ENGLISH} "Unchecked by default: settings (%APPDATA%\Zylunara, including your Catatan notes inside it) and logs (%LocalAppData%\Zylunara\logs) are kept so reinstalling is painless. Check this only for a completely clean removal; deleted notes cannot be recovered."
LangString RUNNING_UNINSTALL ${LANG_INDONESIAN} "Zylunara masih berjalan setelah diminta keluar secara normal.$\r$\n$\r$\nYes = coba lagi (tutup manual dari menu Zylunara > Keluar dulu).$\r$\nNo = paksa tutup proses Zylunara/Berkas/Aplikasi/Updater (taskkill). Reservasi AppBar dan warna caption biasanya pulih, tapi penutupan paksa bisa meninggalkan warna caption sampai aplikasi itu ditutup.$\r$\nCancel = batalkan uninstall."
LangString RUNNING_UNINSTALL ${LANG_ENGLISH} "Zylunara is still running after being asked to quit gracefully.$\r$\n$\r$\nYes = try again (quit manually via the Zylunara menu > Quit first).$\r$\nNo = force-close the Zylunara/Files/Apps/Updater processes (taskkill). The AppBar reservation and caption colors normally recover, but a force-close can leave a caption color until that app is closed.$\r$\nCancel = abort the uninstall."
LangString FORCE_FAILED ${LANG_INDONESIAN} "Proses Zylunara tidak bisa ditutup, jadi uninstall dibatalkan dan tidak ada yang dihapus. Tutup Zylunara manual lalu jalankan uninstall lagi."
LangString FORCE_FAILED ${LANG_ENGLISH} "The Zylunara processes could not be closed, so the uninstall was aborted and nothing was deleted. Quit Zylunara manually and run the uninstaller again."
LangString FINAL_TITLE ${LANG_INDONESIAN} "Uninstall selesai"
LangString FINAL_TITLE ${LANG_ENGLISH} "Uninstall complete"
LangString FINAL_SUBTITLE ${LANG_INDONESIAN} "Persisnya yang tersisa di komputer ini:"
LangString FINAL_SUBTITLE ${LANG_ENGLISH} "Exactly what remains on this PC:"
LangString REMAINS_KEPT ${LANG_INDONESIAN} "Dihapus: folder program, shortcut Start Menu, nilai autostart Run, entri uninstall, dan folder staging update.$\r$\nTetap disimpan (pilihan bawaan):"
LangString REMAINS_KEPT ${LANG_ENGLISH} "Removed: program folder, Start Menu shortcut, autostart Run value, uninstall entry, and update staging folder.$\r$\nKept (the default choice):"
LangString REMAINS_PURGED ${LANG_INDONESIAN} "Dihapus: folder program, shortcut Start Menu, nilai autostart Run, entri uninstall, folder staging update, pengaturan + catatan, dan log.$\r$\nYang tersisa hanya ringkasan uninstall ini:"
LangString REMAINS_PURGED ${LANG_ENGLISH} "Removed: program folder, Start Menu shortcut, autostart Run value, uninstall entry, update staging folder, settings + notes, and logs.$\r$\nThe only thing left is this uninstall summary:"
LangString DARKMODE_NOTE ${LANG_INDONESIAN} "Catatan mode gelap: kalau kamu pernah mengganti Mode Gelap dari pusat kontrol Zylunara, itu mengubah pengaturan Windows (HKCU ...\Themes\Personalize, AppsUseLightTheme/SystemUsesLightTheme). Itu pengaturan Windows, jadi dibiarkan seperti yang kamu setel dan tidak diubah uninstaller. Ubah balik lewat Pengaturan Windows > Personalisasi > Warna."
LangString DARKMODE_NOTE ${LANG_ENGLISH} "Dark-mode note: if you ever toggled Dark Mode from the Zylunara control center, that changed a Windows setting (HKCU ...\Themes\Personalize, AppsUseLightTheme/SystemUsesLightTheme). It is a Windows setting, so it is left exactly as you set it and the uninstaller does not change it. Change it back in Windows Settings > Personalization > Colors."
LangString CAPTION_NOTE ${LANG_INDONESIAN} "Warna caption title bar yang diselaraskan Zylunara kembali ke nilai aslinya saat shell keluar (sudah terjadi di awal uninstall ini). Explorer tidak pernah diganti dan tidak ada hook/injeksi yang ditinggalkan."
LangString CAPTION_NOTE ${LANG_ENGLISH} "Title-bar caption colors harmonized by Zylunara revert to their original values when the shell exits (already done at the start of this uninstall). Explorer was never replaced and no hooks/injection are left behind."

VIProductVersion "0.20.0.0"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "${APPNAME}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "CompanyName" "${PUBLISHER}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "Zylunara ${VERSION} per-user installer"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "MIT OR Apache-2.0"

; ---------------------------------------------------------------------------
; Helpers (installer and uninstaller need separate copies in NSIS)
; ---------------------------------------------------------------------------
; Push "line" / Call LogLine. Appends to %LocalAppData%\Zylunara\logs\install.log.
; Clobbers $0/$1.
Function LogLine
  Pop $0
  CreateDirectory "$LOCALAPPDATA\Zylunara\logs"
  ClearErrors
  FileOpen $1 "$LOCALAPPDATA\Zylunara\logs\install.log" a
  IfErrors log_done
  FileWrite $1 "$0$\r$\n"
  FileClose $1
  log_done:
FunctionEnd

; Push "line" / Call un.LogLine. Writes to $UninstallLogPath, which starts as
; install.log and switches to %TEMP%\zylunara-uninstall.log if the user purges
; settings+logs (so the summary survives the purge). Clobbers $0/$1.
Function un.LogLine
  Pop $0
  ClearErrors
  FileOpen $1 "$UninstallLogPath" a
  IfErrors un_log_done
  FileWrite $1 "$0$\r$\n"
  FileClose $1
  un_log_done:
FunctionEnd

; Push "path" / Call FileLocked -> Pop $0 (1 = locked/running, 0 = free/missing).
; Opens the exe for write with no sharing; a running exe fails that open.
; The handle is closed immediately and nothing is written. Clobbers $0/$1/$2.
Function FileLocked
  Pop $1
  StrCpy $0 0
  IfFileExists "$1" 0 file_locked_done
  System::Call 'kernel32::CreateFileW(w "$1", i 1073741824, i 0, i 0, i 3, i 0, i 0) i .r2'
  ${If} $2 == -1
    StrCpy $0 1
  ${Else}
    System::Call 'kernel32::CloseHandle(i $2)'
  ${EndIf}
  file_locked_done:
  Push $0
FunctionEnd

Function un.FileLocked
  Pop $1
  StrCpy $0 0
  IfFileExists "$1" 0 un_file_locked_done
  System::Call 'kernel32::CreateFileW(w "$1", i 1073741824, i 0, i 0, i 3, i 0, i 0) i .r2'
  ${If} $2 == -1
    StrCpy $0 1
  ${Else}
    System::Call 'kernel32::CloseHandle(i $2)'
  ${EndIf}
  un_file_locked_done:
  Push $0
FunctionEnd

; Call AnyLocked -> Pop $0 (1 if any Zylunara exe in $INSTDIR is running).
Function AnyLocked
  Push "$INSTDIR\zylunara.exe"
  Call FileLocked
  Pop $3
  Push "$INSTDIR\zylunara-files.exe"
  Call FileLocked
  Pop $4
  Push "$INSTDIR\zylunara-apps.exe"
  Call FileLocked
  Pop $5
  Push "$INSTDIR\zylunara-updater.exe"
  Call FileLocked
  Pop $6
  IntOp $3 $3 | $4
  IntOp $3 $3 | $5
  IntOp $3 $3 | $6
  Push $3
FunctionEnd

Function un.AnyLocked
  Push "$INSTDIR\zylunara.exe"
  Call un.FileLocked
  Pop $3
  Push "$INSTDIR\zylunara-files.exe"
  Call un.FileLocked
  Pop $4
  Push "$INSTDIR\zylunara-apps.exe"
  Call un.FileLocked
  Pop $5
  Push "$INSTDIR\zylunara-updater.exe"
  Call un.FileLocked
  Pop $6
  IntOp $3 $3 | $4
  IntOp $3 $3 | $5
  IntOp $3 $3 | $6
  Push $3
FunctionEnd

; ---------------------------------------------------------------------------
; Installer
; ---------------------------------------------------------------------------
Function .onInit
  SetShellVarContext current
  SetRegView 64
  StrCpy $StagingDir "$LOCALAPPDATA\Programs\Zylunara.staging"
  StrCpy $BackupDir "$LOCALAPPDATA\Programs\Zylunara.backup-old"
  ; Autostart checkbox: unchecked by default. On upgrade, reflect the current
  ; Run value instead of silently turning a user's autostart off; the user
  ; can still uncheck it on the options page to remove it.
  StrCpy $AutostartState ${BST_UNCHECKED}
  ReadRegStr $0 HKCU "${RUN_KEY}" "Zylunara"
  ${If} $0 != ""
    StrCpy $AutostartState ${BST_CHECKED}
  ${EndIf}
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "Zylunara ${VERSION} hanya untuk Windows 64-bit (x64).$\r$\nZylunara ${VERSION} requires 64-bit (x64) Windows."
    Abort
  ${EndIf}
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "Zylunara butuh Windows 10 atau 11 (dibuat dan dites untuk Windows 11).$\r$\nZylunara needs Windows 10 or 11 (built and tested for Windows 11)."
    Abort
  ${EndIf}
  !insertmacro MUI_LANGDLL_DISPLAY
FunctionEnd

Function OptionsPageCreate
  !insertmacro MUI_HEADER_TEXT "$(OPT_TITLE)" "$(OPT_SUBTITLE)"
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}
  ${NSD_CreateCheckbox} 0 10u 100% 12u "$(AUTOSTART_CHECK)"
  Pop $AutostartCheckbox
  ${NSD_SetState} $AutostartCheckbox $AutostartState
  ${NSD_CreateLabel} 0 28u 100% 42u "$(AUTOSTART_EXPLAIN)"
  Pop $0
  ${NSD_CreateLabel} 0 82u 100% 52u "$(INSTALL_LOCATION)"
  Pop $0
  nsDialogs::Show
FunctionEnd

Function OptionsPageLeave
  ${NSD_GetState} $AutostartCheckbox $AutostartState
FunctionEnd

Section "Zylunara" SEC_MAIN
  SetShellVarContext current
  SetRegView 64
  CreateDirectory "$LOCALAPPDATA\Zylunara\logs"
  Push "=== Zylunara ${VERSION} install ==="
  Call LogLine
  Push "Target: $INSTDIR (per-user, no admin). Settings: $APPDATA\Zylunara\settings.toml"
  Call LogLine

  ; 1. Ask a running shell to quit gracefully (--quit releases the AppBar
  ;    reservation), then wait up to ~5 s for all Zylunara exes to unlock.
  quit_retry:
  IfFileExists "$INSTDIR\zylunara.exe" 0 wait_loop
    DetailPrint "Meminta Zylunara yang berjalan untuk keluar / Asking running Zylunara to quit..."
    ExecWait '"$INSTDIR\zylunara.exe" --quit' $0
    Push "Ran zylunara.exe --quit before install (exit code $0)."
    Call LogLine
  wait_loop:
  StrCpy $7 0
  wait_more:
  Call AnyLocked
  Pop $0
  ${If} $0 == 0
    Goto unlocked
  ${EndIf}
  IntOp $7 $7 + 1
  ${If} $7 >= 10
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(RUNNING_INSTALL)" IDRETRY quit_retry
    Push "Install aborted by user: Zylunara still running. Existing installation unchanged."
    Call LogLine
    Abort
  ${EndIf}
  Sleep 500
  Goto wait_more
  unlocked:

  ; 2. Recover from a previously interrupted swap, if any: a leftover backup
  ;    with no install dir means the swap died midway -> restore it. A backup
  ;    next to a live install dir is stale -> remove it.
  ${If} ${FileExists} "$BackupDir\*.*"
    ${If} ${FileExists} "$INSTDIR\*.*"
      RMDir /r "$BackupDir"
      Push "Removed stale backup folder $BackupDir."
      Call LogLine
    ${Else}
      Rename "$BackupDir" "$INSTDIR"
      Push "Recovered previous installation from $BackupDir."
      Call LogLine
    ${EndIf}
  ${EndIf}

  ; 3. Stage everything next to the target first. The live install dir is
  ;    not touched until the staged payload is complete and verified, so a
  ;    failed install never leaves a half-installed shell.
  RMDir /r "$StagingDir"
  CreateDirectory "$StagingDir"
  SetOutPath "$StagingDir"
  File "${PAYLOAD_DIR}\zylunara.exe"
  File "${PAYLOAD_DIR}\zylunara-files.exe"
  File "${PAYLOAD_DIR}\zylunara-apps.exe"
  File "${PAYLOAD_DIR}\zylunara-updater.exe"
  File "${PAYLOAD_DIR}\LICENSE-MIT"
  File "${PAYLOAD_DIR}\LICENSE-APACHE"
  File "${PAYLOAD_DIR}\README.md"
  File "${PAYLOAD_DIR}\CHANGELOG.md"
  WriteUninstaller "$StagingDir\uninstall.exe"

  StrCpy $8 1
  IfFileExists "$StagingDir\zylunara.exe" +2 0
    StrCpy $8 0
  IfFileExists "$StagingDir\zylunara-files.exe" +2 0
    StrCpy $8 0
  IfFileExists "$StagingDir\zylunara-apps.exe" +2 0
    StrCpy $8 0
  IfFileExists "$StagingDir\zylunara-updater.exe" +2 0
    StrCpy $8 0
  IfFileExists "$StagingDir\uninstall.exe" +2 0
    StrCpy $8 0
  ${If} $8 == 0
    RMDir /r "$StagingDir"
    Push "Install FAILED: staged payload incomplete; staging removed, existing installation unchanged."
    Call LogLine
    MessageBox MB_OK|MB_ICONSTOP "$(INSTALL_FAILED)"
    Abort
  ${EndIf}
  Push "Staged payload verified in $StagingDir."
  Call LogLine

  ; 4. Swap staging into place (same volume, rename). Keep the old install
  ;    as backup until the new one is in place; roll back on failure.
  CreateDirectory "$LOCALAPPDATA\Programs"
  ${If} ${FileExists} "$INSTDIR\*.*"
    ClearErrors
    Rename "$INSTDIR" "$BackupDir"
    IfErrors swap_failed
    ClearErrors
    Rename "$StagingDir" "$INSTDIR"
    IfErrors swap_rollback
    RMDir /r "$BackupDir"
    Push "Upgraded in place: staging renamed to $INSTDIR, old version backup removed."
    Call LogLine
    Goto swap_done
    swap_rollback:
    Rename "$BackupDir" "$INSTDIR"
    RMDir /r "$StagingDir"
    Push "Install FAILED during swap; previous installation restored from backup."
    Call LogLine
    MessageBox MB_OK|MB_ICONSTOP "$(INSTALL_FAILED)"
    Abort
    swap_failed:
    RMDir /r "$StagingDir"
    Push "Install FAILED: could not move existing $INSTDIR aside; it was left unchanged."
    Call LogLine
    MessageBox MB_OK|MB_ICONSTOP "$(INSTALL_FAILED)"
    Abort
  ${Else}
    ClearErrors
    Rename "$StagingDir" "$INSTDIR"
    IfErrors fresh_failed
    Push "Fresh install: staging renamed to $INSTDIR."
    Call LogLine
    Goto swap_done
    fresh_failed:
    RMDir /r "$StagingDir"
    Push "Install FAILED: could not move staging into $INSTDIR."
    Call LogLine
    MessageBox MB_OK|MB_ICONSTOP "$(INSTALL_FAILED)"
    Abort
  ${EndIf}
  swap_done:

  ; 5. Start Menu shortcut (per-user: $SMPROGRAMS follows SetShellVarContext).
  SetOutPath "$INSTDIR"
  CreateShortCut "$SMPROGRAMS\Zylunara.lnk" "$INSTDIR\zylunara.exe" "" "$INSTDIR\zylunara.exe" 0
  Push "Start Menu shortcut: $SMPROGRAMS\Zylunara.lnk"
  Call LogLine

  ; 6. Add/Remove Programs entry (HKCU) with real installed size.
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegStr HKCU "${ARP_KEY}" "DisplayName" "Zylunara"
  WriteRegStr HKCU "${ARP_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${ARP_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${ARP_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${ARP_KEY}" "DisplayIcon" "$INSTDIR\zylunara.exe"
  WriteRegStr HKCU "${ARP_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${ARP_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${ARP_KEY}" "EstimatedSize" $0
  WriteRegDWORD HKCU "${ARP_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${ARP_KEY}" "NoRepair" 1
  Push "Uninstall entry: HKCU\${ARP_KEY} (DisplayVersion ${VERSION}, EstimatedSize $0 KB)."
  Call LogLine

  ; 7. Autostart: only if the user checked the box (default unchecked).
  ;    Unchecked also removes a pre-existing value, because on upgrade the
  ;    checkbox reflected the current state, so unchecking is explicit.
  ${If} $AutostartState == ${BST_CHECKED}
    WriteRegStr HKCU "${RUN_KEY}" "Zylunara" '"$INSTDIR\zylunara.exe" --autostart'
    Push 'Autostart ON (user choice): HKCU Run "Zylunara" = "$INSTDIR\zylunara.exe" --autostart'
    Call LogLine
  ${Else}
    DeleteRegValue HKCU "${RUN_KEY}" "Zylunara"
    Push "Autostart OFF (default / user choice): no HKCU Run value."
    Call LogLine
  ${EndIf}

  Push "Install complete. Nothing was written to Program Files or HKLM. Settings and logs are kept on uninstall unless the purge box is checked there."
  Call LogLine
SectionEnd

; ---------------------------------------------------------------------------
; Uninstaller
; ---------------------------------------------------------------------------
Function un.onInit
  SetShellVarContext current
  SetRegView 64
  StrCpy $StagingDir "$LOCALAPPDATA\Programs\Zylunara.staging"
  StrCpy $BackupDir "$LOCALAPPDATA\Programs\Zylunara.backup-old"
  StrCpy $PurgeState ${BST_UNCHECKED}
  CreateDirectory "$LOCALAPPDATA\Zylunara\logs"
  StrCpy $UninstallLogPath "$LOCALAPPDATA\Zylunara\logs\install.log"
  !insertmacro MUI_LANGDLL_DISPLAY
FunctionEnd

Function un.OptionsPageCreate
  !insertmacro MUI_HEADER_TEXT "$(UNOPT_TITLE)" "$(UNOPT_SUBTITLE)"
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}
  ${NSD_CreateCheckbox} 0 10u 100% 12u "$(PURGE_CHECK)"
  Pop $PurgeCheckbox
  ${NSD_SetState} $PurgeCheckbox $PurgeState
  ${NSD_CreateLabel} 0 28u 100% 64u "$(PURGE_EXPLAIN)"
  Pop $0
  nsDialogs::Show
FunctionEnd

Function un.OptionsPageLeave
  ${NSD_GetState} $PurgeCheckbox $PurgeState
FunctionEnd

Function un.FinalPageCreate
  !insertmacro MUI_HEADER_TEXT "$(FINAL_TITLE)" "$(FINAL_SUBTITLE)"
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}
  ${NSD_CreateLabel} 0 0 100% 62u "$RemainsText"
  Pop $0
  ${NSD_CreateLabel} 0 66u 100% 52u "$(DARKMODE_NOTE)"
  Pop $0
  ${NSD_CreateLabel} 0 122u 100% 40u "$(CAPTION_NOTE)"
  Pop $0
  nsDialogs::Show
FunctionEnd

Section "Uninstall"
  SetShellVarContext current
  SetRegView 64
  Push "=== Zylunara ${VERSION} uninstall ==="
  Call un.LogLine

  ; 1. Stop the shell gracefully first: --quit makes it unregister its
  ;    AppBar reservation and restore caption colors. Wait ~5 s, then ask
  ;    before ever forcing anything.
  un_quit_retry:
  IfFileExists "$INSTDIR\zylunara.exe" 0 un_wait_loop
    DetailPrint "Meminta Zylunara keluar secara normal / Asking Zylunara to quit gracefully..."
    ExecWait '"$INSTDIR\zylunara.exe" --quit' $0
    Push "Ran zylunara.exe --quit before uninstall (exit code $0)."
    Call un.LogLine
  un_wait_loop:
  StrCpy $7 0
  un_wait_more:
  Call un.AnyLocked
  Pop $0
  ${If} $0 == 0
    Goto un_unlocked
  ${EndIf}
  IntOp $7 $7 + 1
  ${If} $7 >= 10
    MessageBox MB_YESNOCANCEL|MB_ICONEXCLAMATION "$(RUNNING_UNINSTALL)" IDYES un_quit_retry IDNO un_force
    Push "Uninstall aborted by user: Zylunara still running. Nothing was deleted."
    Call un.LogLine
    Abort
  ${EndIf}
  Sleep 500
  Goto un_wait_more

  un_force:
  Push "User chose force-close (taskkill) after graceful quit did not work."
  Call un.LogLine
  ExecWait 'taskkill.exe /F /IM zylunara.exe /IM zylunara-files.exe /IM zylunara-apps.exe /IM zylunara-updater.exe' $0
  Sleep 1000
  Call un.AnyLocked
  Pop $0
  ${If} $0 != 0
    Push "Uninstall FAILED: processes still running after taskkill. Nothing was deleted."
    Call un.LogLine
    MessageBox MB_OK|MB_ICONSTOP "$(FORCE_FAILED)"
    Abort
  ${EndIf}
  un_unlocked:

  ; 2. Remove every integration point, in an order that restores the desktop
  ;    even if a later step fails.
  DeleteRegValue HKCU "${RUN_KEY}" "Zylunara"
  Push 'Removed autostart value HKCU Run "Zylunara" (if it existed).'
  Call un.LogLine
  Delete "$SMPROGRAMS\Zylunara.lnk"
  Push "Removed Start Menu shortcut $SMPROGRAMS\Zylunara.lnk."
  Call un.LogLine
  DeleteRegKey HKCU "${ARP_KEY}"
  Push "Removed uninstall entry HKCU\${ARP_KEY}."
  Call un.LogLine
  RMDir /r "$StagingDir"
  RMDir /r "$BackupDir"
  RMDir /r "$LOCALAPPDATA\Zylunara\update"
  Push "Removed update staging/backup folder $LOCALAPPDATA\Zylunara\update (and any installer staging leftovers)."
  Call un.LogLine
  RMDir /r "$INSTDIR"
  RMDir "$LOCALAPPDATA\Programs"
  Push "Removed program folder $INSTDIR."
  Call un.LogLine

  ; 3. Settings + logs: kept by default, purged only on explicit checkbox.
  ;    Note %APPDATA%\Zylunara also holds Catatan notes; the options page
  ;    says so before the user can check the box.
  ${If} $PurgeState == ${BST_CHECKED}
    RMDir /r "$APPDATA\Zylunara"
    RMDir /r "$LOCALAPPDATA\Zylunara"
    ; install.log just went away with the logs; the summary goes to %TEMP%
    ; so "exactly what remains" is still written down somewhere.
    StrCpy $UninstallLogPath "$TEMP\zylunara-uninstall.log"
    Delete "$UninstallLogPath"
    StrCpy $RemainsText "$(REMAINS_PURGED)$\r$\n$UninstallLogPath"
    Push "=== Zylunara ${VERSION} uninstall summary (settings/logs purged) ==="
    Call un.LogLine
    Push "Removed: $INSTDIR, Start Menu shortcut, HKCU Run autostart value, HKCU uninstall entry, $LOCALAPPDATA\Zylunara\update, $APPDATA\Zylunara (settings + Catatan notes), $LOCALAPPDATA\Zylunara (logs)."
    Call un.LogLine
    Push "Remains: only this summary at $UninstallLogPath (delete it any time)."
    Call un.LogLine
  ${Else}
    StrCpy $RemainsText "$(REMAINS_KEPT)$\r$\n$APPDATA\Zylunara\settings.toml (+ catatan)$\r$\n$LOCALAPPDATA\Zylunara\logs\install.log"
    Push "Kept by default choice: $APPDATA\Zylunara (settings.toml + Catatan notes) and $LOCALAPPDATA\Zylunara\logs. Delete those two folders manually for a fully clean removal, or reinstall and uninstall with the purge box checked."
    Call un.LogLine
  ${EndIf}

  ; 4. Honest notes about the two things uninstall deliberately does not
  ;    touch / that already reverted on shell exit.
  Push "Dark-mode note: the Windows Personalize setting (HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize, AppsUseLightTheme/SystemUsesLightTheme) was left exactly as the user set it; change it back in Windows Settings > Personalization > Colors."
  Call un.LogLine
  Push "Title-bar caption colors reverted when the shell exited at the start of this uninstall (a force-close can leave a cosmetic caption color until that app is closed)."
  Call un.LogLine
  Push "Uninstall complete. Nothing was ever written to Program Files or HKLM, so nothing remains there."
  Call un.LogLine
SectionEnd
