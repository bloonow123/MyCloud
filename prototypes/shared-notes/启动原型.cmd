@echo off
python -B "%~dp0app.py" %*
if errorlevel 1 pause
