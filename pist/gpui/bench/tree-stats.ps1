# Usage: tree-stats.ps1 -RootPid <pid>  -> JSON {processes, privateBytes, cpuSeconds} for the process tree.
param([Parameter(Mandatory=$true)][int]$RootPid)
$all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
$ids = New-Object System.Collections.Generic.HashSet[int]
[void]$ids.Add($RootPid)
do { $n = $ids.Count; foreach ($p in $all) { if ($ids.Contains([int]$p.ParentProcessId)) { [void]$ids.Add([int]$p.ProcessId) } } } while ($ids.Count -ne $n)
$priv = 0L; $cpu = 0.0; $cnt = 0
foreach ($id in $ids) { $p = Get-Process -Id $id -ErrorAction SilentlyContinue; if ($p) { $priv += $p.PrivateMemorySize64; $cpu += $p.TotalProcessorTime.TotalSeconds; $cnt++ } }
@{ processes = $cnt; privateBytes = $priv; cpuSeconds = [math]::Round($cpu, 3) } | ConvertTo-Json -Compress
