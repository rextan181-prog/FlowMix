# Snapshot only FlowMix roots and their WebView2 descendants (no titles, paths,
# arguments, settings, profile data, process control, UI automation or audio).
[CmdletBinding()]
param([ValidateRange(1,2147483647)][int]$RootProcessId,
      [ValidateRange(1,720)][int]$Intervals=12,
      [ValidateRange(1,60)][int]$IntervalSeconds=5)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$explicitRoot = $PSBoundParameters.ContainsKey('RootProcessId')
function Read-Rows {
    @(Get-CimInstance -ClassName Win32_Process -Filter "Name LIKE 'FlowMix%.exe' OR Name = 'msedgewebview2.exe'" -Property Name,ProcessId,ParentProcessId,CreationDate,UserModeTime,KernelModeTime,PrivatePageCount,ThreadCount)
}
function Native-Snapshot($rows, $rootId, $born) {
    $root = @($rows | Where-Object { $_.ProcessId -eq $rootId -and $_.Name -like 'FlowMix*.exe' -and $_.CreationDate -eq $born })
    if ($root.Count -ne 1) { return $null }
    $members = @{}; $members[[uint32]$rootId] = $root[0]
    do {
        $added=$false
        foreach ($p in $rows) {
            $id=[uint32]$p.ProcessId; $parent=[uint32]$p.ParentProcessId
            if ($p.Name -eq 'msedgewebview2.exe' -and !$members.ContainsKey($id) -and $members.ContainsKey($parent) -and $p.CreationDate -ge $members[$parent].CreationDate) {
                $members[$id]=$p; $added=$true
            }
        }
    } while ($added)
    $keys=@(); [double]$cpuTicks=0; [double]$bytes=0; [int]$threads=0
    foreach ($p in $members.Values) {
        if ($null -eq $p.PrivatePageCount -or $null -eq $p.KernelModeTime -or $null -eq $p.UserModeTime) { throw 'Some process counters unavailable; no aggregate emitted.' }
        $keys+=('{0}:{1}' -f $p.ProcessId, $p.CreationDate.ToUniversalTime().Ticks)
        $cpuTicks += ([double]$p.KernelModeTime + [double]$p.UserModeTime)
        $bytes += [double]$p.PrivatePageCount; $threads += [int]$p.ThreadCount
    }
    [pscustomobject]@{Signature=(($keys|Sort-Object)-join ',');CpuSeconds=$cpuTicks/1e7;PrivateMiB=[Math]::Round($bytes/1MB,2);Threads=$threads;Count=$members.Count}
}
$initial=@(Read-Rows)
$roots=@($initial | Where-Object { $_.Name -like 'FlowMix*.exe' -and (!$explicitRoot -or $_.ProcessId -eq $RootProcessId) })
if (!$roots.Count) { Write-Warning 'No matching running FlowMix process. No metrics collected; not a zero reading.'; return }
if ($roots.Count -ne 1) { throw 'More than one FlowMix root. Pass the intended -RootProcessId from Task Manager.' }
$root=$roots[0]; $rootId=$root.ProcessId; $born=$root.CreationDate
$logical=[Environment]::ProcessorCount
$clock=[Diagnostics.Stopwatch]::StartNew()
$prev=Native-Snapshot $initial $rootId $born; $last=$clock.Elapsed.TotalSeconds
for ($i=1; $i -le $Intervals; $i++) {
    Start-Sleep -Seconds $IntervalSeconds
    $next=Native-Snapshot @(Read-Rows) $rootId $born; $now=$clock.Elapsed.TotalSeconds
    if ($null -eq $next) { Write-Warning 'Root exited or PID reused. Measurement stopped; do not combine runs.'; return }
    $secs=$now-$last; $cpuDelta=$next.CpuSeconds-$prev.CpuSeconds; $stable=$next.Signature -eq $prev.Signature -and $cpuDelta -ge 0
    $cpu=$null; if ($stable -and $secs -gt 0) { $cpu=[math]::Round(100*$cpuDelta/($secs*$logical),4) }
    [pscustomobject]@{Utc=[datetime]::UtcNow.ToString('o');Interval=$i;RootPid=$rootId;Seconds=[math]::Round($secs,3);ComparableTree=$stable;VisibleLogicalCPUs=$logical;TreeCPUPercent=$cpu;PrivateMiB=$next.PrivateMiB;Threads=$next.Threads;Processes=$next.Count}
    $prev=$next; $last=$now
}
