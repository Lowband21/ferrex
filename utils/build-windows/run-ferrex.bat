@echo off
echo Starting Ferrex Player...

REM Set server URL if provided as argument
if not "%1"=="" (
    set FERREX_SERVER_URL=%1
    echo Connecting to server: %1
) else (
    if not defined FERREX_SERVER_URL (
        echo.
        echo NOTE: No server URL specified.
        echo To connect to a server, either:
        echo   1. Set FERREX_SERVER_URL environment variable
        echo   2. Run: run-ferrex.bat http://your-server:3000
        echo.
    )
)

REM Launch the application
"%~dp0ferrex-player.exe"

pause
