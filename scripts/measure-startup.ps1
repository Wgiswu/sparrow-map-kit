param(
    [string]$ExePath = "target\release\smk-app.exe",
    [int]$Runs = 5
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path $ExePath)) {
    throw "Executable not found: $ExePath"
}

$samples = @()
for ($i = 1; $i -le $Runs; $i++) {
    $proc = Start-Process -FilePath $ExePath -PassThru
    Start-Sleep -Seconds 3
    if (-not $proc.HasExited) {
        $proc.Kill()
    }
}

$today = (Get-Date).ToString("yyyy-MM-dd")
$logFile = Join-Path ([Environment]::GetFolderPath("MyDocuments")) "SparrowMapKit\logs\smk.log.$today"
if (Test-Path $logFile) {
    $lines = Get-Content $logFile | Where-Object { $_ -match "startup: (process_start|ui_ready)" }
    Write-Host "Found $($lines.Count) startup log entries in $logFile"
    $lines | Select-Object -Last 10
} else {
    Write-Warning "Log file not found: $logFile"
}
