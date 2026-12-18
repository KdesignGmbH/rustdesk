@echo off
setlocal

set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"

set "GIT_BASH="

rem Look for Git on PATH, including cmd\git.exe and mingw64\bin\git.exe.
for /f "delims=" %%I in ('where git.exe 2^>nul') do (
    for %%B in ("%%~dpI..\bin\bash.exe" "%%~dpI..\..\bin\bash.exe") do (
        if not defined GIT_BASH if exist "%%~fB" set "GIT_BASH=%%~fB"
    )
)

rem Check Git for Windows installer registry entries.
for %%K in ("HKCU\SOFTWARE\GitForWindows" "HKLM\SOFTWARE\GitForWindows") do (
    for /f "tokens=2,*" %%A in ('reg query "%%~K" /v InstallPath 2^>nul') do (
        if /i "%%A"=="REG_SZ" if not defined GIT_BASH if exist "%%B\bin\bash.exe" set "GIT_BASH=%%B\bin\bash.exe"
    )
)

rem Check common per-user and system installation locations.
for %%B in (
    "%LOCALAPPDATA%\Programs\Git\bin\bash.exe"
    "%LOCALAPPDATA%\Git\bin\bash.exe"
    "%ProgramFiles%\Git\bin\bash.exe"
    "%ProgramFiles(x86)%\Git\bin\bash.exe"
) do if not defined GIT_BASH if exist "%%~B" set "GIT_BASH=%%~B"

if not defined GIT_BASH (
    echo Git Bash not found. Add Git to PATH or install Git for Windows.
    exit /b 1
)

if not exist "%VSWHERE%" (
    echo Visual Studio Installer not found: "%VSWHERE%"
    exit /b 1
)
if not exist "%GIT_BASH%" (
    echo Git Bash not found: "%GIT_BASH%"
    exit /b 1
)

for /f "usebackq delims=" %%I in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VS_PATH=%%I"

if not defined VS_PATH (
    echo Visual Studio C++ tools not found.
    exit /b 1
)

call "%VS_PATH%\VC\Auxiliary\Build\vcvarsall.bat" x86
if errorlevel 1 exit /b 1

set "MSVC_BIN=%VCToolsInstallDir%bin\Hostx86\x86"
if not exist "%MSVC_BIN%\link.exe" (
    echo MSVC linker not found: "%MSVC_BIN%\link.exe"
    exit /b 1
)

pushd "%~dp0"
"%GIT_BASH%" --noprofile --rcfile "%~dp0msvc-bashrc" -i
popd