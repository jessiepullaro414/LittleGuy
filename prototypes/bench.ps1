# Runs each chat prototype's --bench mode (release builds) and prints a comparison.
# Usage: powershell -File prototypes\bench.ps1 [-Runs 3]
param([int]$Runs = 3)
$root = Split-Path $PSScriptRoot -Parent
$out = Join-Path $env:TEMP "lg-proto-bench"
New-Item -ItemType Directory -Force $out | Out-Null
$rows = @()
foreach ($name in "chat-win32", "chat-egui") {
    $exe = Join-Path $root "target\release\$name.exe"
    if (-not (Test-Path $exe)) { Write-Warning "$exe missing (cargo build --release -p $name)"; continue }
    for ($i = 1; $i -le $Runs; $i++) {
        $json = Join-Path $out "$name-$i.json"
        Remove-Item $json -ErrorAction SilentlyContinue
        $p = Start-Process $exe -ArgumentList "--bench", $json -PassThru
        if (-not $p.WaitForExit(60000)) { $p.Kill(); Write-Warning "$name run $i timed out"; continue }
        $m = (Get-Content $json | ConvertFrom-Json).marks
        $g = @{}; foreach ($x in $m) { $g[$x.name] = $x }
        $rows += [pscustomobject]@{
            proto          = $name
            run            = $i
            ready_ms       = $g.ready.wall_ms
            ready_ws_mb    = $g.ready.working_set_mb
            ready_priv_mb  = $g.ready.private_mb
            stream_cpu_ms  = [math]::Round($g.streamed.cpu_ms - $g.idle_before.cpu_ms, 1)
            stream_wall_ms = [math]::Round($g.streamed.wall_ms - $g.idle_before.wall_ms, 0)
            idle10s_cpu_ms = [math]::Round($g.idle_after.cpu_ms - $g.streamed.cpu_ms, 1)
            end_ws_mb      = $g.idle_after.working_set_mb
            end_priv_mb    = $g.idle_after.private_mb
            peak_ws_mb     = $g.idle_after.peak_working_set_mb
        }
    }
    $rows += [pscustomobject]@{ proto = $name; run = "exe MB"; ready_ms = [math]::Round((Get-Item $exe).Length / 1MB, 2) }
}
$rows | Format-Table -AutoSize
$rows | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $out "summary.json")
