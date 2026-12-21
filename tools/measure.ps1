# Called by build.ps1 with the local Cargo, TEMP and WebView2 loader paths.
$ErrorActionPreference = 'Stop'
$compiled = & cargo.exe test --release --locked --no-run --message-format=json
if ($LASTEXITCODE) { throw 'Benchmark build failed' }
$exe = $compiled | ForEach-Object { ConvertFrom-Json $_ } | Where-Object { $_.executable -and $_.profile.test } | Select-Object -First 1 -ExpandProperty executable
if (!$exe) { throw 'Test binary was not produced' }

function Get-SereinCounters([int]$Owner) {
    $all = Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId
    $ids = @($Owner)
    do {
        $children = @($all | Where-Object { $_.ParentProcessId -in $ids -and $_.ProcessId -notin $ids } | Select-Object -ExpandProperty ProcessId)
        $ids += $children
    } while ($children.Count)
    $gpu = @{}
    foreach ($engine in (Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUEngine -ErrorAction SilentlyContinue)) {
        if ($engine.Name -match '^pid_(\d+)_' -and [int]$Matches[1] -in $ids) {
            $gpu[$engine.Name] = [double]$engine.RunningTime
        }
    }
    $cpu = @{}
    $bytes = 0
    foreach ($proc in (Get-Process -Id $ids -ErrorAction SilentlyContinue)) {
        $cpu[$proc.Id] = $proc.TotalProcessorTime.TotalMilliseconds
        $bytes += $proc.PrivateMemorySize64
    }
    return @{CPU=$cpu; GPU=$gpu; MiB=($bytes / 1MB); Time=[DateTime]::UtcNow}
}

function Get-SereinDelta($Before,$After) {
    $sum = 0.0
    foreach ($key in $Before.Keys) {
        if ($After.ContainsKey($key)) { $sum += [Math]::Max(0.0,($After[$key] - $Before[$key])) }
    }
    return $sum
}

$rows = foreach ($demo in @('tide','orbit')) {
    $env:SEREIN_SAMPLE = $demo
    $log = Join-Path $env:TEMP "$demo.measure"
    $process = Start-Process -FilePath $exe -ArgumentList '--exact','service::diagnostics::sample_renderers','--ignored','--nocapture' -RedirectStandardOutput "$log.out" -RedirectStandardError "$log.err" -WindowStyle Hidden -PassThru
    $marker = Join-Path $env:TEMP "serein-$($process.Id).state"
    $phases = @('play','suspended')
    if ($demo -eq 'orbit') { $phases += 'released' }
    foreach ($phase in $phases) {
        $deadline = [DateTime]::UtcNow.AddSeconds(35)
        while ((Get-Content -LiteralPath $marker -Raw -ErrorAction SilentlyContinue) -ne $phase) {
            if ($process.HasExited -or [DateTime]::UtcNow -gt $deadline) {throw "Renderer unavailable. See $log.err"}
            Start-Sleep -Milliseconds 150
        }
        $a = Get-SereinCounters $process.Id
        Start-Sleep -Seconds 5
        $b = Get-SereinCounters $process.Id
        if ((Get-Content -LiteralPath $marker -Raw) -ne $phase) {throw 'Sampling took too long'}
        $seconds = ($b.Time - $a.Time).TotalSeconds
        $cpu = (Get-SereinDelta $a.CPU $b.CPU) / $seconds / 10 / [Environment]::ProcessorCount
        $gpu = if ($a.GPU.Count -and $b.GPU.Count) {
            [Math]::Round((Get-SereinDelta $a.GPU $b.GPU) / $seconds / 100000,3)
        } else { 'n/a' }
        [pscustomobject]@{
            Demo=$demo; Phase=$phase; Processes=$b.CPU.Count
            CpuPct=[Math]::Round($cpu,3); GpuEngineSumPct=$gpu
            PrivateMiB=[Math]::Round($b.MiB,1); Seconds=[Math]::Round($seconds,2)
        }
    }
    if (!$process.WaitForExit(12000) -or $process.ExitCode) { throw "Benchmark failed. See $log.err" }
}
$rows | Export-Csv (Join-Path $env:TEMP 'serein-measure.csv') -NoTypeInformation
$rows | Format-Table -AutoSize
