param(
    [double]$BudgetMb = $(if ($env:SMK_SIZE_BUDGET_MB) { [double]$env:SMK_SIZE_BUDGET_MB } else { 15.0 })
)

$ErrorActionPreference = "Stop"

$exeCandidates = @(
    "target\release\麻雀地图工具箱.exe",
    "app\src-tauri\target\release\麻雀地图工具箱.exe",
    "target\release\smk-app.exe",
    "app\src-tauri\target\release\smk-app.exe"
)
$exe = $exeCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1

$nsisCandidates = @(
    "target\release\bundle\nsis\*.exe",
    "app\src-tauri\target\release\bundle\nsis\*.exe"
)
$installer = $nsisCandidates | ForEach-Object { Get-ChildItem $_ -ErrorAction SilentlyContinue } | Select-Object -First 1

if ($exe) {
    $exeItem = Get-Item $exe
    $exeMb = [math]::Round($exeItem.Length / 1MB, 2)
    Write-Host "$($exeItem.Name): $exeMb MB"
}
if (-not $installer) {
    Write-Warning "No NSIS installer found."
    exit 0
}

$instMb = [math]::Round($installer.Length / 1MB, 2)
Write-Host "NSIS installer ($($installer.Name)): $instMb MB (budget: $BudgetMb MB)"

if ($env:GITHUB_STEP_SUMMARY) {
    "| Artifact | Size (MB) | Budget (MB) |" | Out-File -FilePath $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8
    "|---|---|---|" | Out-File -FilePath $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8
    if ($exe) { "| $($exeItem.Name) | $exeMb | - |" | Out-File -FilePath $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8 }
    "| $($installer.Name) | $instMb | $BudgetMb |" | Out-File -FilePath $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8
}

if ($instMb -gt $BudgetMb) {
    Write-Error "Installer size $instMb MB exceeds budget $BudgetMb MB!"
    exit 1
}
