@echo off
rem For cmd. Use it with: .jvenv\bin\activate.bat

if defined JV_ENV if defined _JV_OLD_PATH call "%~dp0deactivate.bat"

for %%i in ("%~dp0..") do set "JV_ENV=%%~fi"
set "_JV_OLD_PATH=%PATH%"
set "_JV_OLD_JAVA_HOME=%JAVA_HOME%"
set "_JV_OLD_MAVEN_HOME=%MAVEN_HOME%"
set "_JV_OLD_GRADLE_HOME=%GRADLE_HOME%"
set "_JV_OLD_GROOVY_HOME=%GROOVY_HOME%"

rem The last one ends up first in PATH.
if exist "%JV_ENV%\groovy\" set "GROOVY_HOME=%JV_ENV%\groovy"
if exist "%JV_ENV%\groovy\" set "PATH=%JV_ENV%\groovy\bin;%PATH%"
if exist "%JV_ENV%\gradle\" set "GRADLE_HOME=%JV_ENV%\gradle"
if exist "%JV_ENV%\gradle\" set "PATH=%JV_ENV%\gradle\bin;%PATH%"
if exist "%JV_ENV%\maven\" set "MAVEN_HOME=%JV_ENV%\maven"
if exist "%JV_ENV%\maven\" set "PATH=%JV_ENV%\maven\bin;%PATH%"
if exist "%JV_ENV%\java\" set "JAVA_HOME=%JV_ENV%\java"
if exist "%JV_ENV%\java\" set "PATH=%JV_ENV%\java\bin;%PATH%"
