@echo off
setlocal DisableDelayedExpansion
rem wxkit installer (Windows, native cmd; requires Windows PowerShell and Windows 10 1803+ for curl.exe/tar.exe)
rem
rem Usage (cmd):
rem   curl -fsSL https://raw.githubusercontent.com/liusheng22/wxkit/main/scripts/install-wxkit.cmd -o "%TEMP%\install-wxkit.cmd" && "%TEMP%\install-wxkit.cmd"
rem
rem Options (environment variables):
rem   WXKIT_REPO            default: liusheng22/wxkit
rem   WXKIT_DOWNLOAD_BASE   default: https://github.com (mirror override)
rem   INSTALL_DIR           default: %LOCALAPPDATA%\Programs\wxkit
rem   WXKIT_VERSION         default: latest
rem   WXKIT_NO_PATH_MODIFY  set to skip adding INSTALL_DIR to the user PATH
rem
rem NOTE: keep this file ASCII-only and CRLF.

if not defined WXKIT_REPO set "WXKIT_REPO=liusheng22/wxkit"
if not defined WXKIT_DOWNLOAD_BASE set "WXKIT_DOWNLOAD_BASE=https://github.com"
if not defined INSTALL_DIR set "INSTALL_DIR=%LOCALAPPDATA%\Programs\wxkit"
if not defined WXKIT_VERSION set "WXKIT_VERSION=latest"

rem Pin curl/tar to System32 so user PATH (e.g. Git Bash GNU tar) cannot
rem shadow them: GNU tar rejects "C:\..." paths and zip archives.
set "CURL=%SystemRoot%\System32\curl.exe"
set "TAR=%SystemRoot%\System32\tar.exe"
if not exist "%CURL%" (echo error: curl.exe not found in System32 ^(requires Windows 10 1803+^)& exit /b 1)
if not exist "%TAR%" (echo error: tar.exe not found in System32 ^(requires Windows 10 1803+^)& exit /b 1)

set "PS=%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe"
if not exist "%PS%" (echo error: Windows PowerShell not found& exit /b 1)
set "ASSET=wxkit-x86_64-windows.zip"
if "%WXKIT_VERSION%"=="latest" (
  set "BASE=%WXKIT_DOWNLOAD_BASE%/%WXKIT_REPO%/releases/latest/download"
) else (
  set "BASE=%WXKIT_DOWNLOAD_BASE%/%WXKIT_REPO%/releases/download/%WXKIT_VERSION%"
)

set "TMPDIR=%TEMP%\wxkit-%RANDOM%-%RANDOM%"
mkdir "%TMPDIR%" || exit /b 1
call :install
set "RESULT=%ERRORLEVEL%"
if exist "%TMPDIR%" rmdir /s /q "%TMPDIR%"
endlocal & exit /b %RESULT%

:install
echo download: "%BASE%/%ASSET%"
"%CURL%" -fsSL --retry 3 -o "%TMPDIR%\wxkit.zip" "%BASE%/%ASSET%" || exit /b 1
"%CURL%" -fsSL --retry 3 -o "%TMPDIR%\SHA256SUMS" "%BASE%/SHA256SUMS" || exit /b 1
"%PS%" -NoProfile -NonInteractive -Command "$ErrorActionPreference='Stop'; $lines=@(Get-Content -LiteralPath (Join-Path $env:TMPDIR 'SHA256SUMS') | Where-Object { ($_ -split '\s+')[1] -ceq $env:ASSET }); if ($lines.Count -ne 1 -or $lines[0] -notmatch '^([0-9a-f]{64})\s+\S+$') { exit 1 }; $expected=($lines[0] -split '\s+')[0]; if ((Get-FileHash -LiteralPath (Join-Path $env:TMPDIR 'wxkit.zip') -Algorithm SHA256).Hash -ne $expected) { exit 1 }" || (echo error: SHA-256 verification failed& exit /b 1)

"%TAR%" -xf "%TMPDIR%\wxkit.zip" -C "%TMPDIR%" || (echo error: extract failed& exit /b 1)

if not exist "%TMPDIR%\wxkit.exe" (echo error: wxkit.exe not found in package& exit /b 1)

if not exist "%INSTALL_DIR%" (mkdir "%INSTALL_DIR%" || exit /b 1)

rem Windows does not allow overwriting a running exe, but renaming it is fine.
set "BACKED_UP="
if exist "%INSTALL_DIR%\wxkit.exe" (
  move /y "%INSTALL_DIR%\wxkit.exe" "%INSTALL_DIR%\wxkit.exe.old" >nul || (echo error: cannot move old wxkit.exe& exit /b 1)
  set "BACKED_UP=1"
)
copy /y "%TMPDIR%\wxkit.exe" "%INSTALL_DIR%\wxkit.exe" >nul || (
  echo error: copy failed
  if defined BACKED_UP (
    move /y "%INSTALL_DIR%\wxkit.exe.old" "%INSTALL_DIR%\wxkit.exe" >nul || echo error: restore failed, backup kept as wxkit.exe.old
  )
  exit /b 1
)
if defined BACKED_UP del /q "%INSTALL_DIR%\wxkit.exe.old" >nul 2>nul

echo installed: "%INSTALL_DIR%\wxkit.exe"
echo verify: wxkit --help

if defined WXKIT_NO_PATH_MODIFY (
  echo skipped PATH modification ^(WXKIT_NO_PATH_MODIFY is set^)
  exit /b 0
)

set "USER_PATH="
for /f "skip=2 tokens=2,*" %%a in ('reg query "HKCU\Environment" /v Path 2^>nul') do set "USER_PATH=%%b"

if defined USER_PATH (
  "%PS%" -NoProfile -NonInteractive -Command "if (($env:USER_PATH -split ';') -notcontains $env:INSTALL_DIR) { exit 1 }" && (
    echo PATH already contains "%INSTALL_DIR%"
    exit /b 0
  )
)

if not defined USER_PATH (
  set "NEW_PATH=%INSTALL_DIR%"
) else (
  set "NEW_PATH=%USER_PATH%;%INSTALL_DIR%"
)

reg add "HKCU\Environment" /v Path /t REG_EXPAND_SZ /d "%NEW_PATH%" /f >nul || (
  echo warn: failed to update user PATH, add "%INSTALL_DIR%" manually
  exit /b 0
)
echo added "%INSTALL_DIR%" to user PATH ^(takes effect in new terminals^)
exit /b 0
