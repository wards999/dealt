@echo off
rem Runs cargo with the Visual Studio Build Tools 2022 compiler.
rem Rust picks the newest Visual Studio by itself, and on this PC that one
rem (Visual Studio 18) has no C++ desktop libraries, so linking fails.
rem Usage: build-windows            builds the app
rem        build-windows test       runs the tests
setlocal
set "VCVARS=%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
if exist "%VCVARS%" call "%VCVARS%" >nul 2>nul
cd /d "%~dp0"
if "%~1"=="" (
  cargo +stable-x86_64-pc-windows-msvc build --release
) else (
  cargo +stable-x86_64-pc-windows-msvc %*
)
