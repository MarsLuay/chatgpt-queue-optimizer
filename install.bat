@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem The existing native launcher bootstraps Cargo and installs the extension.
"%~dp0Installers\Install ChatGPT Queue Optimizer.bat" %*
