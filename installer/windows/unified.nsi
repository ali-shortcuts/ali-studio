; unified v0.1 - Windows installer (NSIS 3, Unicode, per-user, no admin).
;
; STATUS (honest): the real Windows unified.exe (PE32+ x86-64, cross-built
; on Linux via zig cc) is packaged by this script
; into dist\windows\unified-v0.1-windows-x86_64-setup.exe. That setup was
; built and verified as an NSIS archive on Linux (makensis v3.09,
; user-local toolchain), but it has NOT yet been installed, run, or
; uninstalled on real Windows. That proof is still pending Ali's machine:
; install, run `unified.exe doctor`, check the gateway health endpoint,
; then uninstall and verify nothing remains (install folder, Start Menu
; shortcuts, registry keys). Steps: installer\README.md.
; Caveat: an earlier binary had the media crate (ali-studio) built with
; opt-level=0 (OOM at higher levels in the build environment); the
; opt-level of the currently packaged exe was not re-verified in the
; packaging lane. Rebuild on a high-RAM machine before a final release.
; The setup is unsigned, so Windows SmartScreen may warn on first run.
;
; Per-user install (RequestExecutionLevel user, HKCU only):
;   %LOCALAPPDATA%\unified\
;     unified.exe                  the binary
;     config\unified.json          default config (echo provider, 8787);
;                                  an existing config is KEPT on reinstall
;     data\                        runtime home: logs, memory, TLS,
;                                  bugs.jsonl monitor, one-browser
;                                  profile (website logins/tokens)
;     README.md                    guide (English only)
;     LICENSE-MIT, LICENSE-APACHE  project licences (MIT OR Apache-2.0)
;     THIRD-PARTY-NOTICES.md       third-party notices
;     OFL.txt                      bundled Liberation Sans licence
;     webchat\                     English web-chat assets (also embedded)
;     .unified-install-marker.txt  ownership marker (uninstall guard)
;     uninstall.exe                complete uninstaller
;   Start Menu\unified\ shortcuts (unified doctor, README, Uninstall)
;   HKCU Add/Remove Programs entry + HKCU\Software\unified
;
; The binary discovers <install>\config\unified.json relative to the exe
; and resolves data to the sibling data\ folder, so no environment
; variable and no PATH change is needed (or made). Everything the tool
; creates by default therefore lives inside the install tree.
;
; Complete uninstall removes ALL of the above, including config, monitor
; and token/profile files inside data\. Safety guard, mirroring the Linux
; uninstaller's manifest rule: the uninstaller refuses to delete
; $INSTDIR unless our marker + unified.exe are present and $INSTDIR is
; not a protected location (Windows, Program Files, profile root, ...).
; Files the user deliberately pointed elsewhere (custom UNIFIED_HOME,
; custom profile_dir, a dev .unified\ folder) are not touched.
; Do not store personal files in the install folder: uninstall deletes
; that folder entirely.
;
; Build (from repo root; the checksummed binary in dist\windows\ is the
; single input, so the setup always packages exactly that file):
;   cargo build --release -p unified --target x86_64-pc-windows-gnu
;   copy target\x86_64-pc-windows-gnu\release\unified.exe dist\windows\
;   makensis installer\windows\unified.nsi
; Output: dist\windows\unified-v0.1-windows-x86_64-setup.exe
; Overrides: makensis /DUNIFIED_EXE=path\to\unified.exe
;                     /DOUT_FILE=path\to\setup.exe

Unicode True
RequestExecutionLevel user
; Low-memory compression (wave 12): /SOLID lzma on the ~62 MB exe died
; repeatedly (bus error) under shared-memory pressure in the build
; environment. Non-solid lzma with a 1 MB dictionary compresses each
; file separately and needs far less RAM, at the cost of a somewhat
; larger setup. The packaged unified.exe is byte-identical either way.
SetCompressor lzma
SetCompressorDictSize 1
ShowInstDetails show
ShowUninstDetails show

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!define APP_NAME "unified"
!define APP_VERSION "v0.1"
!define APP_PUBLISHER "ali-shortcuts"
!define REG_UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\unified"
!define REG_APP "Software\unified"
!define MARKER ".unified-install-marker.txt"

; Repo root is two levels up from installer\windows\.
!ifndef UNIFIED_EXE
  !define UNIFIED_EXE "..\..\dist\windows\unified.exe"
!endif
!ifndef README_MD
  !define README_MD "..\README.md"
!endif
!ifndef LICENSE_MIT
  !define LICENSE_MIT "..\..\LICENSE-MIT"
!endif
!ifndef LICENSE_APACHE
  !define LICENSE_APACHE "..\..\LICENSE-APACHE"
!endif
!ifndef THIRD_PARTY_NOTICES
  !define THIRD_PARTY_NOTICES "..\..\THIRD-PARTY-NOTICES.md"
!endif
!ifndef OFL_TXT
  !define OFL_TXT "..\..\crates\ali-studio\assets\OFL.txt"
!endif
!ifndef WEBCHAT_DIR
  !define WEBCHAT_DIR "..\..\webchat"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "..\..\dist\windows\unified-v0.1-windows-x86_64-setup.exe"
!endif

!define DISPLAY_NAME "${APP_NAME} ${APP_VERSION}"

Name "${DISPLAY_NAME}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\unified"
InstallDirRegKey HKCU "${REG_APP}" "InstallDir"
BrandingText "${DISPLAY_NAME}"

; NOTE: no VIProductVersion on purpose. User-visible versions are exactly
; two numbers (v0.1); a four-part file version would break that rule.

; --- MUI interface -------------------------------------------------------
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION "RunDoctor"
!define MUI_FINISHPAGE_RUN_TEXT "$(MSG_RUN_DOCTOR)"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

; English only (owner rule 2026-12-22: shipped product is fully English).
!insertmacro MUI_LANGUAGE "English"

LangString MSG_RUN_DOCTOR ${LANG_ENGLISH} "Run unified doctor now"
LangString MSG_INSTALLED ${LANG_ENGLISH} "Installed ${DISPLAY_NAME} into $INSTDIR"
LangString MSG_RUN_HINT ${LANG_ENGLISH} "Run: $INSTDIR\unified.exe doctor   (config: $INSTDIR\config\unified.json, data: $INSTDIR\data)"
LangString MSG_CONFIG_KEPT ${LANG_ENGLISH} "Existing config kept (not overwritten): $INSTDIR\config\unified.json"
LangString MSG_CLOSE_FIRST ${LANG_ENGLISH} "If unified is currently running, close it before upgrading."
LangString MSG_OLD_COPY ${LANG_ENGLISH} "Note: an older unified install exists at $R8 and was left untouched; uninstall it separately if you no longer need it."
LangString MSG_NOT_OURS ${LANG_ENGLISH} "$INSTDIR already contains a unified.exe that this installer did not create (no ownership marker). Refusing to overwrite it. Choose another folder."
LangString MSG_UNINSTALLED ${LANG_ENGLISH} "${DISPLAY_NAME} completely removed: binary, config, data/logs/monitor/profile, shortcuts and registry keys. Nothing of unified remains."
LangString MSG_UNSAFE ${LANG_ENGLISH} "Refusing to delete $INSTDIR: it is not a dedicated unified install folder (ownership marker missing, or a protected location). Nothing was removed."
LangString MSG_LEFTOVER ${LANG_ENGLISH} "Some files in $INSTDIR were in use and are scheduled for deletion at next restart."
LangString MSG_SHORTCUT_UNINSTALL ${LANG_ENGLISH} "Uninstall unified"

; --- Protected-directory guard (shared by installer + uninstaller) -------
; Pushes "1" when $INSTDIR is a location that must never be recursively
; deleted or installed into directly, else "0".
!macro DEFINE_PROTECTED_CHECK PREFIX
Function ${PREFIX}CheckProtectedDir
  StrCpy $R9 "0"
  StrLen $R7 $INSTDIR
  ${If} $R7 <= 3
    StrCpy $R9 "1"
  ${EndIf}
  ${If} $INSTDIR == $WINDIR
  ${OrIf} $INSTDIR == $SYSDIR
  ${OrIf} $INSTDIR == $PROGRAMFILES
  ${OrIf} $INSTDIR == $PROGRAMFILES64
  ${OrIf} $INSTDIR == $PROFILE
  ${OrIf} $INSTDIR == $LOCALAPPDATA
  ${OrIf} $INSTDIR == $APPDATA
  ${OrIf} $INSTDIR == $DESKTOP
  ${OrIf} $INSTDIR == $DOCUMENTS
  ${OrIf} $INSTDIR == $SMPROGRAMS
  ${OrIf} $INSTDIR == $STARTMENU
  ${OrIf} $INSTDIR == $TEMP
    StrCpy $R9 "1"
  ${EndIf}
  Push $R9
FunctionEnd
!macroend
!insertmacro DEFINE_PROTECTED_CHECK ""
!insertmacro DEFINE_PROTECTED_CHECK "un."

; Finish-page "run doctor" checkbox: console stays open afterwards.
Function RunDoctor
  Exec '"$SYSDIR\cmd.exe" /k "$INSTDIR\unified.exe" doctor'
FunctionEnd

Function .onInit
  SetShellVarContext current
FunctionEnd

Function un.onInit
  SetShellVarContext current
FunctionEnd

; Refuse protected locations already on the directory page.
Function .onVerifyInstDir
  Call CheckProtectedDir
  Pop $R9
  ${If} $R9 == "1"
    Abort
  ${EndIf}
FunctionEnd

Section "Install"
  ; Silent /D= installs bypass .onVerifyInstDir; check again here.
  Call CheckProtectedDir
  Pop $R9
  ${If} $R9 == "1"
    DetailPrint "$(MSG_UNSAFE)"
    MessageBox MB_OK|MB_ICONSTOP "$(MSG_UNSAFE)" /SD IDOK
    Abort
  ${EndIf}

  ; Never overwrite a unified.exe we do not own (mirrors install.sh).
  ${If} ${FileExists} "$INSTDIR\unified.exe"
  ${AndIfNot} ${FileExists} "$INSTDIR\${MARKER}"
    DetailPrint "$(MSG_NOT_OURS)"
    MessageBox MB_OK|MB_ICONSTOP "$(MSG_NOT_OURS)" /SD IDOK
    Abort
  ${EndIf}

  DetailPrint "$(MSG_CLOSE_FIRST)"

  SetOutPath "$INSTDIR"
  File "/oname=unified.exe" "${UNIFIED_EXE}"
  File "/oname=README.md" "${README_MD}"
  File "/oname=LICENSE-MIT" "${LICENSE_MIT}"
  File "/oname=LICENSE-APACHE" "${LICENSE_APACHE}"
  File "/oname=THIRD-PARTY-NOTICES.md" "${THIRD_PARTY_NOTICES}"
  File "/oname=OFL.txt" "${OFL_TXT}"
  ; Web-chat assets (required; package-windows.ps1 verifies they exist
  ; before makensis, and makensis itself fails on a missing File).
  SetOutPath "$INSTDIR\webchat"
  File "/oname=index.html" "${WEBCHAT_DIR}\index.html"
  File "/oname=style.css" "${WEBCHAT_DIR}\style.css"
  File "/oname=logic.js" "${WEBCHAT_DIR}\logic.js"
  File "/oname=app.js" "${WEBCHAT_DIR}\app.js"
  File "/oname=README.md" "${WEBCHAT_DIR}\README.md"
  SetOutPath "$INSTDIR"

  ; Default config: same built-in echo provider the binary uses with no
  ; config file, so the gateway works live with zero setup. data_dir /
  ; bug_monitor_path / website profile are pinned inside the install
  ; tree (relative to the config file) so monitor and login/token files
  ; are removed by the uninstaller. An existing config is kept as-is.
  CreateDirectory "$INSTDIR\config"
  ${If} ${FileExists} "$INSTDIR\config\unified.json"
    DetailPrint "$(MSG_CONFIG_KEPT)"
  ${Else}
    FileOpen $0 "$INSTDIR\config\unified.json" w
    FileWrite $0 "{$\r$\n"
    FileWrite $0 "  $\"lang$\": $\"en$\",$\r$\n"
    FileWrite $0 "  $\"port$\": 8787,$\r$\n"
    FileWrite $0 "  $\"data_dir$\": $\"../data$\",$\r$\n"
    FileWrite $0 "  $\"bug_monitor_path$\": $\"../data/bugs.jsonl$\",$\r$\n"
    FileWrite $0 "  $\"website$\": {$\"profile_dir$\": $\"../data/one-browser/profile$\", $\"cdp_port$\": 9222},$\r$\n"
    FileWrite $0 "  $\"providers$\": [{$\r$\n"
    FileWrite $0 "    $\"id$\": $\"builtin-echo$\", $\"kind$\": $\"echo$\", $\"base_url$\": $\"$\",$\r$\n"
    FileWrite $0 "    $\"models$\": [$\"echo-1$\"], $\"priority$\": 1000, $\"enabled$\": true$\r$\n"
    FileWrite $0 "  }],$\r$\n"
    FileWrite $0 "  $\"news_feeds$\": []$\r$\n"
    FileWrite $0 "}$\r$\n"
    FileClose $0
  ${EndIf}

  ; Runtime home (logs, memory, TLS, monitor, browser profile).
  CreateDirectory "$INSTDIR\data"

  ; Ownership marker: the uninstaller deletes $INSTDIR recursively only
  ; when this file (and unified.exe) prove the folder is ours.
  FileOpen $0 "$INSTDIR\${MARKER}" w
  FileWrite $0 "unified ${APP_VERSION} per-user install$\r$\n"
  FileWrite $0 "install_dir=$INSTDIR$\r$\n"
  FileWrite $0 "Complete uninstall deletes this whole folder, including config and data.$\r$\n"
  FileClose $0

  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Start Menu shortcuts (per-user). The main shortcut opens a console
  ; that stays open after `doctor`, ready for further unified commands.
  CreateDirectory "$SMPROGRAMS\unified"
  CreateShortcut "$SMPROGRAMS\unified\unified.lnk" "$SYSDIR\cmd.exe" \
    '/k "$INSTDIR\unified.exe" doctor' "$INSTDIR\unified.exe" 0
  CreateShortcut "$SMPROGRAMS\unified\unified README.lnk" "$INSTDIR\README.md"
  CreateShortcut "$SMPROGRAMS\unified\$(MSG_SHORTCUT_UNINSTALL).lnk" "$INSTDIR\uninstall.exe"

  ; An older install in a different folder is reported, never silently
  ; deleted (it may hold the user's config/data).
  ReadRegStr $R8 HKCU "${REG_APP}" "InstallDir"
  ${If} $R8 != ""
  ${AndIf} $R8 != $INSTDIR
  ${AndIf} ${FileExists} "$R8\${MARKER}"
    DetailPrint "$(MSG_OLD_COPY)"
  ${EndIf}

  WriteRegStr HKCU "${REG_APP}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${REG_UNINSTALL}" "DisplayName" "${DISPLAY_NAME}"
  WriteRegStr HKCU "${REG_UNINSTALL}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${REG_UNINSTALL}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${REG_UNINSTALL}" "DisplayIcon" "$INSTDIR\unified.exe"
  WriteRegStr HKCU "${REG_UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${REG_UNINSTALL}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegStr HKCU "${REG_UNINSTALL}" "QuietUninstallString" "$\"$INSTDIR\uninstall.exe$\" /S"
  WriteRegDWORD HKCU "${REG_UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${REG_UNINSTALL}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${REG_UNINSTALL}" "EstimatedSize" $0

  DetailPrint "$(MSG_INSTALLED)"
  DetailPrint "$(MSG_RUN_HINT)"
SectionEnd

Section "Uninstall"
  ; Complete uninstall, guarded: only a dedicated folder we created
  ; (marker + binary present, not a protected location) is deleted
  ; recursively. This removes binary, config, data/logs/memory/TLS,
  ; monitor file, browser profile with logins/tokens, README, marker
  ; and the uninstaller itself. (NSIS runs the uninstaller from a temp
  ; copy, so deleting $INSTDIR here is safe.)
  Call un.CheckProtectedDir
  Pop $R9
  ${If} $R9 == "1"
  ${OrIfNot} ${FileExists} "$INSTDIR\${MARKER}"
  ${OrIfNot} ${FileExists} "$INSTDIR\unified.exe"
    DetailPrint "$(MSG_UNSAFE)"
    MessageBox MB_OK|MB_ICONSTOP "$(MSG_UNSAFE)" /SD IDOK
    Abort
  ${EndIf}

  RMDir /r /REBOOTOK "$INSTDIR"
  ${If} ${FileExists} "$INSTDIR\*.*"
    DetailPrint "$(MSG_LEFTOVER)"
  ${EndIf}

  ; Dedicated Start Menu folder (fixed path, ours alone).
  RMDir /r "$SMPROGRAMS\unified"

  DeleteRegKey HKCU "${REG_UNINSTALL}"
  DeleteRegKey HKCU "${REG_APP}"

  DetailPrint "$(MSG_UNINSTALLED)"
SectionEnd
