param([int]$TimeoutSeconds = 90)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out = Join-Path $root 'out\v33-format-probe'
Write-Host "Intel hardware JPEG probe: $out (timeout ${TimeoutSeconds}s)"
$info = [System.Diagnostics.ProcessStartInfo]::new()
$info.FileName = Join-Path $out 'jpeg_probe.exe'
$info.WorkingDirectory = $out
$info.UseShellExecute = $false
$proc = [System.Diagnostics.Process]::Start($info)
$processHandle = $proc.Handle
if (-not $proc.WaitForExit($TimeoutSeconds * 1000)) {
    $proc.Kill()
    $proc.WaitForExit()
    throw "Intel JPEG probe exceeded ${TimeoutSeconds}s hard timeout"
}
$exitCode = $proc.ExitCode
$proc.Dispose()
if ($exitCode -ne 0) { throw "Intel JPEG probe exited $exitCode" }
$reportPath = Join-Path $out 'intel-jpeg-report.json'
$data = [System.IO.File]::ReadAllText($reportPath) | ConvertFrom-Json
Write-Host "Probe exit=0, report cases=$($data.cases.Count), hardware_only=$($data.hardware_only)"
$data.cases | Select-Object operation,memory,query,init,submit,sync,color_pass,wic_color_pass,failure,code | Format-Table -AutoSize
