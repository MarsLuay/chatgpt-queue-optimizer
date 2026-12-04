@echo off
setlocal EnableExtensions DisableDelayedExpansion
pushd "%~dp0..\.." || exit /b 1
set "REPO_ROOT=%CD%"
set "WORKSPACE=%REPO_ROOT%\Installers\native"
set "MANIFEST=%WORKSPACE%\Cargo.toml"
set "TARGET=%WORKSPACE%\target"
set "SHARED=%REPO_ROOT%\..\..\libraries\rust-build\build.bat"
set "MODE=%RUST_BUILD_PROFILE%"
if not defined MODE set "MODE=build"
if /I "%MODE%"=="uninstall" goto :uninstall
if /I "%MODE%"=="dev" goto :dev
if /I "%MODE%"=="build" goto :release
if /I "%MODE%"=="fast-build" goto :fast

echo RUST_BUILD_PROFILE must be dev, build, fast-build, or uninstall. 1>&2
set "RESULT=2"
goto :finish

:dev
set "BUILD_FLAG=--dev"
set "PROFILE_DIR=debug"
goto :build

:release
set "BUILD_FLAG=--build"
set "PROFILE_DIR=release"
goto :build

:fast
set "BUILD_FLAG=--fast-build"
set "PROFILE_DIR=rust-build-fast-release\release"
goto :build

:build
if exist "%SHARED%" goto :shared_build
if /I "%MODE%"=="fast-build" goto :missing_shared
if /I "%MODE%"=="build" goto :fallback_release
cargo build --manifest-path "%MANIFEST%" --target-dir "%TARGET%" --bin cpo-release
set "RESULT=%ERRORLEVEL%"
goto :run

:fallback_release
cargo build --release --manifest-path "%MANIFEST%" --target-dir "%TARGET%" --bin cpo-release
set "RESULT=%ERRORLEVEL%"
goto :run

:shared_build
call "%SHARED%" %BUILD_FLAG% --workspace "%WORKSPACE%" --target-dir "%TARGET%" --package cpo-release --bin cpo-release --no-sync
set "RESULT=%ERRORLEVEL%"
if not "%RESULT%"=="0" goto :finish
call "%SHARED%" --register-cargo-target "%TARGET%" --workspace "%WORKSPACE%"
if errorlevel 1 echo Warning: Cargo target was not adopted for shared cache cleanup. 1>&2
set "RESULT=0"

:run
if not "%RESULT%"=="0" goto :finish
pushd "%REPO_ROOT%"
"%TARGET%\%PROFILE_DIR%\cpo-release.exe" %*
set "RESULT=%ERRORLEVEL%"
popd
goto :finish

:missing_shared
echo fast-build requires the ObsidianNotes libraries/rust-build checkout. 1>&2
set "RESULT=2"
goto :finish

:uninstall
if not exist "%TARGET%\." goto :no_cache
if not exist "%SHARED%" goto :fallback_clean
call "%SHARED%" --register-cargo-target "%TARGET%" --workspace "%WORKSPACE%"
set "RESULT=%ERRORLEVEL%"
if not "%RESULT%"=="0" goto :finish
call "%SHARED%" --uninstall --workspace "%WORKSPACE%" --target-dir "%TARGET%"
set "RESULT=%ERRORLEVEL%"
goto :finish

:fallback_clean
cargo clean --manifest-path "%MANIFEST%" --target-dir "%TARGET%"
set "RESULT=%ERRORLEVEL%"
goto :finish

:no_cache
echo No native Cargo target cache exists.
set "RESULT=0"

:finish
popd
if "%RESULT%"=="0" echo Native CLI command completed.
exit /b %RESULT%
