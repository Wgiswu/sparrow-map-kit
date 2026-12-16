param(
    [int]$Tiles = 100000,
    [int]$Concurrency = 64
)

$ErrorActionPreference = "Stop"

Write-Host "=== 1. Criterion 覆盖算法基准 (cover_10k_z18) ==="
cargo bench -p smk-geo --bench cover --no-run
$benchExe = Get-ChildItem (Join-Path $PSScriptRoot "..\target\release\build\smk-geo\*\out\cover-*.exe") |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1
if (-not $benchExe) {
    throw "未找到 cover bench 可执行文件"
}
& $benchExe.FullName --bench --quick --noplot

Write-Host "`n=== 2. Release 构建 CLI ==="
cargo build --release -p smk-cli
$smkExe = Join-Path $PSScriptRoot "..\target\release\smk.exe"
if (-not (Test-Path $smkExe)) {
    throw "未找到 Release CLI: $smkExe"
}

Write-Host "`n=== 3. 本地 Mock 10 万瓦片下载压测与峰值 RSS 采样 ==="
$tmpOut = [System.IO.Path]::GetTempFileName()
$tmpErr = [System.IO.Path]::GetTempFileName()
$proc = Start-Process -FilePath $smkExe `
    -ArgumentList @("bench", "download", "--tiles", "$Tiles", "--concurrency", "$Concurrency") `
    -RedirectStandardOutput $tmpOut `
    -RedirectStandardError $tmpErr `
    -NoNewWindow `
    -PassThru

$peakWs = 0L
while (-not $proc.HasExited) {
    try {
        $p = Get-Process -Id $proc.Id -ErrorAction Stop
        if ($p.WorkingSet64 -gt $peakWs) {
            $peakWs = $p.WorkingSet64
        }
    } catch {
        break
    }
    Start-Sleep -Milliseconds 200
}
$proc.WaitForExit()
$stdout = Get-Content $tmpOut -Raw
$stderr = Get-Content $tmpErr -Raw
Remove-Item $tmpOut, $tmpErr -Force -ErrorAction SilentlyContinue

Write-Host $stdout.Trim()
if ($stderr) { Write-Host $stderr.Trim() }
$peakMb = [math]::Round($peakWs / 1MB, 2)
Write-Host "peak_working_set_mb=$peakMb MB (budget: 150 MB)"

Write-Host "`n=== 4. 强杀进程续传不变量验证 (scenario_h / I1-I3) ==="
cargo test -p smk-cli --test cli_smoke scenario_h
