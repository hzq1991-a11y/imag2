$ErrorActionPreference = 'Stop'
& python (Join-Path $PSScriptRoot 'e2e.py') @args
exit $LASTEXITCODE
