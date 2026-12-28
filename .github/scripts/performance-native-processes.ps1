# Dot-sourced by the existing isolated desktop harness. No global process
# termination, name-only matching, command-line or credential collection.
function Get-NativePerfSample([Diagnostics.Process]$Desktop, [Collections.Generic.HashSet[string]]$Known) {
    $sampleStart = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    if ($Desktop.HasExited) { throw 'Desktop exited during native performance run.' }
    # One local snapshot of process ancestry/counters; no WMI remote computer.
    $all = @(Get-CimInstance -ClassName Win32_Process -Property ProcessId,ParentProcessId,CreationDate,Name,WorkingSetSize,PrivatePageCount,KernelModeTime,UserModeTime)
    $rootProc = @($all | Where-Object { $_.ProcessId -eq $Desktop.Id })
    if ($rootProc.Count -ne 1 -or $null -eq $rootProc[0].CreationDate) { throw 'Owned desktop process not present in process snapshot.' }
    $actualStart = [datetime]$rootProc[0].CreationDate
    if ([Math]::Abs(($actualStart.ToUniversalTime() - $Desktop.StartTime.ToUniversalTime()).TotalSeconds) -gt 2) { throw 'Desktop PID identity changed.' }

    $selected = @{}
    $keys = @{}
    foreach ($p in $all) {
        if ($null -eq $p.CreationDate) { continue }
        $birth = ([datetime]$p.CreationDate).ToUniversalTime().Ticks
        $key = "$($p.ProcessId):$birth"
        $keys[[uint32]$p.ProcessId] = $key
        if ($p.ProcessId -eq $Desktop.Id -or $Known.Contains($key)) { $selected[[uint32]$p.ProcessId] = $p }
    }
    # Descendants are selected by exact ancestry and creation ordering; a
    # known child's surviving descendants remain in future snapshots.
    do {
        $changed = $false
        foreach ($p in $all) {
            if ($null -eq $p.CreationDate) { continue }
            $pidKey = [uint32]$p.ProcessId
            $parentKey = [uint32]$p.ParentProcessId
            if (-not $selected.ContainsKey($pidKey) -and $selected.ContainsKey($parentKey) -and ([datetime]$selected[$parentKey].CreationDate) -le ([datetime]$p.CreationDate)) {
                $selected[$pidKey] = $p
                $changed = $true
            }
        }
    } while ($changed)
    $rows = @(
        foreach ($p in $selected.Values) {
            $key = $keys[[uint32]$p.ProcessId]
            [void]$Known.Add($key)
            if ($null -eq $p.WorkingSetSize -or $null -eq $p.PrivatePageCount -or $null -eq $p.KernelModeTime -or $null -eq $p.UserModeTime) { throw 'Missing sampled process counter.' }
            [ordered]@{
                identity = $key; name = $p.Name
                working_set_bytes = [long]$p.WorkingSetSize
                private_bytes = [long]$p.PrivatePageCount
                cpu_seconds = (([double]$p.KernelModeTime + [double]$p.UserModeTime) / 10000000)
            }
        }
    )
    return [ordered]@{epoch_ms=$sampleStart; observer_ms=([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()-$sampleStart); processes=$rows}
}
