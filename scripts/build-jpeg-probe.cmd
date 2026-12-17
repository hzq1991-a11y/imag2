@echo off
setlocal
call C:\BuildTools\VC\Auxiliary\Build\vcvars64.bat
if errorlevel 1 exit /b 1
cd /d "%~dp0.."
if not exist out\v33-format-probe mkdir out\v33-format-probe
cl /nologo /std:c++17 /EHsc /utf-8 /O2 /I third_party\libvpl\include scripts\jpeg_probe.cpp /Foout\v33-format-probe\jpeg_probe.obj /Feout\v33-format-probe\jpeg_probe.exe /link windowscodecs.lib ole32.lib oleaut32.lib d3d11.lib dxgi.lib
exit /b %errorlevel%
