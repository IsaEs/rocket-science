# Hosted Windows synthetic probe only. No deployment, user session, or production binary.
param(
    [Parameter(Mandatory)][string] $Source,
    [Parameter(Mandatory)][string] $Scratch,
    [Parameter(Mandatory)][string] $Report
)
$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$Source = (Resolve-Path $Source).Path
$Scratch = [IO.Path]::GetFullPath($Scratch)
$Report = [IO.Path]::GetFullPath($Report)
if (Test-Path $Scratch) { throw 'Scratch must be new.' }
if (Test-Path $Report) { throw 'Existing report must not be overwritten.' }
$null = New-Item -ItemType Directory -Path $Scratch
$null = New-Item -ItemType Directory -Force -Path (Split-Path $Report)
$Pin = 'dae5f99965b8da7f845223060411f6ad9058de72'
$GpuiLock = '2a749f4339da8908907e2d3e88ab28f15edab8b24cd5cda210289f7370607944'
$TedLock = 'fb041ec4548b050dd40f586963f7729fa2ebb42ab58d69fc10923573209ff499'
$result = [ordered]@{
    schema=1; report_only=$true; native_windows_pilot=$true
    production_migration_authorized=$false; comparable_to_ted_app=$false
    matched_viewport_stratum=$false; viewport_comparisons=@()
    target_viewport_logical_px=@{viewport_width=900;viewport_height=600;list_width=900;list_height=536}
    vdi_verified=$false; native_scanout_verified=$false; gpu_mode_verified=$false
    gpui_source=$Pin; gpui_lock_sha256=$GpuiLock; ted_lock_sha256=$TedLock
    ted_head=$null; actual_gpui_head=$null; actual_gpui_lock_sha256=$null; actual_ted_lock_sha256=$null
    gpui_prebuild_status_count=$null; user_interactive=[Environment]::UserInteractive
    rustc=$null; os=[Environment]::OSVersion.VersionString
    architecture=[System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString()
    logical_processors=[Environment]::ProcessorCount
    build=@{}; runs=@(); outcome='started'; failure_stage=$null
    limits=@(
        'Both arms are standalone full-list fixtures, not TED with daemon/terminal.',
        'GPUI second-frame PRE-draw marker observes preceding dirty draw/prepaint versus WebView two requestAnimationFrame callbacks; not scanout timestamps.',
        'Startup uses external observer clock; ready-marker poll overhead is included.',
        'Process ancestry sampled counters; private committed bytes, CPU lower bounds, not exclusive RAM or renderer attribution.',
        'Predetermined 900x600 logical client viewport; 900x536 list with no visible scrollbar in either arm. GPUI bounded client resize is included in startup.'
        'Viewport/list geometry and DPI must match across arms and the predetermined target; unmatched geometry is reported without a matched comparison.'
        'No system install, no company data, no VDI or production superiority claim.'
    )
}
function Save-Report { $result | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $Report -Encoding utf8 }
Save-Report
$stage='preflight-runner'
try {
    if (-not $IsWindows -or $result.architecture -ne 'X64' -or -not [Environment]::UserInteractive) {
        throw 'Interactive isolated Windows x64 runner required.'
    }
    $stage='preflight-ted-head'
    $result.ted_head=(& git -C $Repo rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'TED commit unavailable.' }
    $stage='preflight-gpui-head'
    $result.actual_gpui_head=(& git -C $Source rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0 -or $result.actual_gpui_head -ne $Pin) { throw 'GPUI commit mismatch.' }
    $stage='preflight-gpui-lock'
    $result.actual_gpui_lock_sha256=(Get-FileHash -LiteralPath (Join-Path $Source 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($result.actual_gpui_lock_sha256 -ne $GpuiLock) { throw 'GPUI lock mismatch.' }
    $stage='preflight-ted-lock'
    $result.actual_ted_lock_sha256=(Get-FileHash -LiteralPath (Join-Path $Repo 'ted/Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($result.actual_ted_lock_sha256 -ne $TedLock) { throw 'TED lock mismatch; re-pin separately.' }
    $stage='preflight-gpui-clean'
    $clean=@(& git -C $Source status --porcelain=v1 --untracked-files=all)
    $statusExit=$LASTEXITCODE
    $result.gpui_prebuild_status_count=$clean.Count
    if ($statusExit -ne 0 -or $clean.Count -ne 0) { throw 'GPUI source not clean.' }
    & git -C $Source diff --quiet HEAD --
    if ($LASTEXITCODE -ne 0) { throw 'Tracked GPUI source differs.' }
    $stage='preflight-ted-clean'
    & git -C $Repo diff --quiet HEAD --
    if ($LASTEXITCODE -ne 0) { throw 'Tracked TED source differs.' }
    $stage='preflight-toolchain'
    Push-Location $Source
    try {
        $result.rustc=(& rustc -vV)-join "`n"
        if ($LASTEXITCODE -ne 0 -or $result.rustc -notmatch '(?m)^release: 1[.]100[.]0$' -or $result.rustc -notmatch '(?m)^host: x86_64-pc-windows-msvc$') {
            throw 'Exact Rust 1.100 MSVC required.'
        }
    } finally { Pop-Location }
    Save-Report
    $stage='build-gpui'
    $gpuiExample=Join-Path $Source 'crates/gpui/examples/ted_issue_pilot.rs'
    if (Test-Path $gpuiExample) { throw 'Existing GPUI example denied.' }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'gpui-issue-pilot.rs') -Destination $gpuiExample
    $result.build.gpui_fixture_sha256=(Get-FileHash $gpuiExample -Algorithm SHA256).Hash.ToLowerInvariant()
    $env:CARGO_BUILD_JOBS='2'
    $env:CARGO_INCREMENTAL='0'
    $env:GIT_TERMINAL_PROMPT='0'
    $env:CARGO_TARGET_DIR=Join-Path $Scratch 'gpui-target'
    $timer=[Diagnostics.Stopwatch]::StartNew()
    Push-Location $Source
    try {
        & cargo build --locked --release -p gpui --example ted_issue_pilot --target x86_64-pc-windows-msvc
        if ($LASTEXITCODE -ne 0) { throw 'GPUI fixture build failed.' }
    } finally { Pop-Location }
    $result.build.gpui_build_ms=$timer.ElapsedMilliseconds
    & git -C $Source diff --quiet HEAD --
    if ($LASTEXITCODE -ne 0) { throw 'Tracked GPUI source changed.' }
    if ((Get-FileHash (Join-Path $Source 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant() -ne $GpuiLock) { throw 'GPUI lock changed.' }
    $after=@(& git -C $Source status --porcelain=v1 --untracked-files=all)
    if ($LASTEXITCODE -ne 0 -or $after.Count -ne 1 -or $after[0] -ne '?? crates/gpui/examples/ted_issue_pilot.rs') { throw 'Unexpected GPUI checkout change.' }
    $gpuiExe=Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc/release/examples/ted_issue_pilot.exe'
    $result.build.gpui_exe_sha256=(Get-FileHash $gpuiExe -Algorithm SHA256).Hash.ToLowerInvariant()
    Save-Report
    $stage='build-webview'
    $ted=Join-Path $Repo 'ted'
    $examples=Join-Path $ted 'examples'
    $null=New-Item -ItemType Directory -Force -Path $examples
    $webviewExample=Join-Path $examples 'native_issue_pilot.rs'
    if (Test-Path $webviewExample) { throw 'Existing WebView example denied.' }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'webview-issue-pilot.rs') -Destination $webviewExample
    $result.build.webview_fixture_sha256=(Get-FileHash $webviewExample -Algorithm SHA256).Hash.ToLowerInvariant()
    $result.build.webview_html_sha256=(Get-FileHash (Join-Path $PSScriptRoot 'webview-issue-pilot.html') -Algorithm SHA256).Hash.ToLowerInvariant()
    $env:CARGO_TARGET_DIR=Join-Path $Scratch 'webview-target'
    $timer=[Diagnostics.Stopwatch]::StartNew()
    Push-Location $ted
    try {
        & cargo build --locked --release --example native_issue_pilot --target x86_64-pc-windows-msvc
        if ($LASTEXITCODE -ne 0) { throw 'WebView fixture build failed.' }
    } finally { Pop-Location }
    $result.build.webview_build_ms=$timer.ElapsedMilliseconds
    if ((Get-FileHash (Join-Path $ted 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant() -ne $TedLock) { throw 'TED lock changed.' }
    & git -C $Repo diff --quiet HEAD --
    if ($LASTEXITCODE -ne 0) { throw 'Tracked TED source changed.' }
    $webviewExe=Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc/release/examples/native_issue_pilot.exe'
    $result.build.webview_exe_sha256=(Get-FileHash $webviewExe -Algorithm SHA256).Hash.ToLowerInvariant()
    Save-Report

    # Existing exact process identity/ancestry sampler. Never enumerate or kill by process name.
    . (Join-Path $Repo '.github/scripts/performance-native-processes.ps1')
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class PilotForeground {
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);
}
'@
    $shell = New-Object -ComObject WScript.Shell
    function Assert-OwnedForeground([Diagnostics.Process] $child) {
        if ($child.HasExited) { throw 'Owned fixture exited.' }
        $null = $shell.AppActivate($child.Id)
        Start-Sleep -Milliseconds 80
        [uint32]$foregroundPid=0
        $null=[PilotForeground]::GetWindowThreadProcessId([PilotForeground]::GetForegroundWindow(),[ref]$foregroundPid)
        if ($foregroundPid -ne [uint32]$child.Id) { throw 'Foreground is not the owned fixture; no input sent.' }
    }

    function Summarize-Samples([Object[]]$rows) {
        if ($rows.Count -lt 2) { return @{available=$false;sample_count=$rows.Count} }
        $private=@($rows | ForEach-Object { ($_.processes | Measure-Object -Property private_bytes -Sum).Sum })
        [double]$cpu=0
        for($i=1;$i -lt $rows.Count;$i++){
            $before=@{}
            foreach($p in $rows[$i-1].processes){$before[$p.identity]=$p.cpu_seconds}
            foreach($p in $rows[$i].processes){
                if($before.ContainsKey($p.identity)){$cpu+=[Math]::Max(0,[double]$p.cpu_seconds-[double]$before[$p.identity])}
            }
        }
        $elapsed=($rows[-1].epoch_ms-$rows[0].epoch_ms)/1000.0
        $oneCore=if($elapsed -gt 0){[Math]::Round(100*$cpu/$elapsed,3)}else{$null}
        return [ordered]@{available=$true;sample_count=$rows.Count;covered_seconds=$elapsed
            private_first_mib=[Math]::Round($private[0]/1MB,3);private_last_mib=[Math]::Round($private[-1]/1MB,3)
            private_peak_mib=[Math]::Round(($private|Measure-Object -Maximum).Maximum/1MB,3)
            sampled_cpu_seconds_lower_bound=[Math]::Round($cpu,3)
            one_core_cpu_percent_lower_bound=$oneCore}
    }

    function Observe-Arm([string]$Arm,[string]$Exe,[int]$Count,[string]$Fixture,[int]$Order) {
        $runDir=Join-Path $Scratch ("run-{0}-{1}-{2}" -f $Count,$Order,$Arm)
        $null=New-Item -ItemType Directory -Path $runDir
        $output=Join-Path $runDir 'stdout.txt'
        $errors=Join-Path $runDir 'stderr.txt'
        $markerFile=Join-Path $runDir 'markers.jsonl'
        $arguments=@(('"{0}"' -f $Fixture))
        if ($Arm -eq 'webview') { $arguments += ('"{0}"' -f (Join-Path $runDir 'profile')) }
        $arguments += ('"{0}"' -f $markerFile)
        $record=[ordered]@{
            arm=$Arm; issue_count=$Count; order=$Order
            fixture_sha256=(Get-FileHash $Fixture -Algorithm SHA256).Hash.ToLowerInvariant()
            executable_sha256=(Get-FileHash $Exe -Algorithm SHA256).Hash.ToLowerInvariant()
            first_window_ms=$null; ready_marker_ms=$null; ready_evidence=$null; events=@(); samples=@(); process_summary=$null
            sampled_cleanup_confirmed=$false; outcome='started'
        }
        $samples=[Collections.Generic.List[Object]]::new()
        $events=[Collections.Generic.List[Object]]::new()
        $known=[Collections.Generic.HashSet[string]]::new()
        $tracker=@{last=-1000;first_window=$null}
        $watch=[Diagnostics.Stopwatch]::StartNew()
        $child=Start-Process -FilePath $Exe -ArgumentList $arguments -WorkingDirectory $runDir -RedirectStandardOutput $output -RedirectStandardError $errors -PassThru
        try {
            function Observe-Sample {
                $child.Refresh()
                if ($child.HasExited) { throw 'Fixture exited before observation.' }
                if ($null -eq $tracker.first_window -and $child.MainWindowHandle -ne [IntPtr]::Zero) {
                    $tracker.first_window=$watch.ElapsedMilliseconds
                }
                if ($watch.ElapsedMilliseconds - $tracker.last -ge 1000) {
                    try { $samples.Add((Get-NativePerfSample $child $known)); $tracker.last=$watch.ElapsedMilliseconds }
                    catch { if ($events.Count -gt 0) { throw }; $tracker.last=$watch.ElapsedMilliseconds }
                }
            }
            function Wait-Event([int]$Sequence) {
                $deadline=$watch.ElapsedMilliseconds+20000
                do {
                    Observe-Sample
                    $found=@()
                    if (Test-Path $markerFile) {
                        foreach ($line in (Get-Content -LiteralPath $markerFile)) {
                            if ($line.StartsWith('PILOT ')) {
                                try {
                                    $row=$line.Substring(6) | ConvertFrom-Json -AsHashtable -ErrorAction Stop
                                    if ($row.seq -eq $Sequence) { $found+=,$row }
                                } catch { # A partial final line can be observed while the process writes.
                                }
                            }
                        }
                    }
                    if ($found.Count -gt 1) { throw 'Duplicate event sequence.' }
                    if ($found.Count -eq 1) { return $found[0] }
                    Start-Sleep -Milliseconds 25
                } while ($watch.ElapsedMilliseconds -lt $deadline)
                throw 'Fixture event deadline exceeded.'
            }
            function Validate-Event($event,[string]$operation,[int]$N,[string]$Selected,[int]$ScrollExpected) {
                if ($event.operation -ne $operation -or $event.count -ne $N -or $event.selected -ne $Selected) {
                    throw 'Fixture operation, count or selection mismatch.'
                }
                if ($event.observation -ne $(if($Arm -eq 'gpui'){'gpui_second_frame_pre_draw_marker'}else{'webview_two_animation_frames'}) -or
                    $null -eq $event.frame_observation_ms -or -not [double]::IsFinite([double]$event.frame_observation_ms) -or $event.frame_observation_ms -lt 0) { throw 'Invalid frame observation.' }
                if ($null -eq $event.scroll_px -or -not [double]::IsFinite([double]$event.scroll_px) -or [Math]::Abs([double]$event.scroll_px - $ScrollExpected) -gt 2) { throw 'Fixture scroll observation mismatch.' }
                if ($event.materialized_rows -ne $N -or $event.selected_visible -isnot [bool] -or -not $event.selected_visible) {
                    throw 'Realized row count or selected visibility mismatch.'
                }
                foreach ($field in @('viewport_width','viewport_height','list_width','list_height','device_pixel_ratio','selected_row_height')) {
                    if ($null -eq $event[$field] -or -not [double]::IsFinite([double]$event[$field]) -or [double]$event[$field] -le 0) {
                        throw 'Realized viewport, DPI or row geometry unavailable.'
                    }
                }
                if ([Math]::Abs([double]$event.selected_row_height-28) -gt 1) { throw 'Realized row height differs.' }
                if ($operation -ne 'ready') {
                    foreach ($field in @('viewport_width','viewport_height','list_width','list_height','selected_row_height')) {
                        if ([Math]::Abs([double]$event[$field]-[double]$record.ready_evidence[$field]) -gt 1) { throw 'Viewport changed during arm.' }
                    }
                    if ([Math]::Abs([double]$event.device_pixel_ratio-[double]$record.ready_evidence.device_pixel_ratio) -gt 0.01) { throw 'DPI changed during arm.' }
                }
                if (($operation -eq 'activate' -and $event.activated -ne $Selected) -or
                    ($operation -in @('ready','filter','clear','page_down','down') -and $null -ne $event.activated)) {
                    throw 'Fixture activation mismatch.'
                }
            }
            $ready=Wait-Event 0
            $record.ready_evidence=$ready
            if ($Arm -eq 'gpui' -and ($null -eq $ready.calibration_frames -or
                $ready.calibration_frames -notin (1..8))) { throw 'Bounded client calibration evidence missing.' }
            Validate-Event $ready 'ready' $Count 'DEMO-1' 0
            $record.ready_marker_ms=$watch.ElapsedMilliseconds
            Assert-OwnedForeground $child
            Observe-Sample
            $record.first_window_ms=$tracker.first_window
            if ($null -eq $record.first_window_ms) { throw 'Owned window observation unavailable.' }
            # Pre-declared first cycle warm-up; eight measured cycles each.
            $seq=0
            for ($cycle=0;$cycle -lt 9;$cycle++) {
                $operations=@(
                    @{key='{F2}'; name='filter'; count=1; selected="DEMO-$Count"; scroll=0},
                    @{key='{F3}'; name='clear'; count=$Count; selected='DEMO-1'; scroll=0},
                    @{key='{PGDN}'; name='page_down'; count=$Count; selected='DEMO-25'; scroll=672},
                    @{key='{DOWN}'; name='down'; count=$Count; selected='DEMO-26'; scroll=672},
                    @{key='{ENTER}'; name='activate'; count=$Count; selected='DEMO-26'; scroll=672}
                )
                foreach ($op in $operations) {
                    Assert-OwnedForeground $child
                    $seq++
                    $inputAt=$watch.ElapsedMilliseconds
                    $shell.SendKeys($op.key)
                    $event=Wait-Event $seq
                    $event.warmup=($cycle -eq 0)
                    $event.driver_to_marker_ms=$watch.ElapsedMilliseconds-$inputAt
                    $event.validated=$false
                    $events.Add($event)
                    Validate-Event $event $op.name $op.count $op.selected $op.scroll
                    $event.validated=$true
                    Start-Sleep -Milliseconds 35
                }
            }
            # Bounded settle retained for process observation, not leak proof.
            $settle=$watch.ElapsedMilliseconds+3000
            while ($watch.ElapsedMilliseconds -lt $settle) { Observe-Sample; Start-Sleep -Milliseconds 50 }
            $record.outcome='verified_fixture'
        } finally {
            $record.events=@($events.ToArray())
            $record.samples=@($samples.ToArray())
            $record.process_summary=Summarize-Samples $record.samples
            if (-not $child.HasExited) {
                $null=$child.CloseMainWindow()
                if (-not $child.WaitForExit(4000)) {
                    # Only the owned fixture Process object and its descendant tree.
                    $child.Kill($true)
                    $null=$child.WaitForExit(4000)
                }
            }
            # Observe known descendant identity leftovers, never terminate name matches.
            $cleanupWatch=[Diagnostics.Stopwatch]::StartNew()
            do {
                Start-Sleep -Milliseconds 500
                $left=@(Get-CimInstance Win32_Process -Property ProcessId,CreationDate | Where-Object {
                    $null -ne $_.CreationDate -and $known.Contains("$($_.ProcessId):$(([datetime]$_.CreationDate).ToUniversalTime().Ticks)")
                })
            } while ($left.Count -gt 0 -and $cleanupWatch.ElapsedMilliseconds -lt 8000)
            $record.sampled_cleanup_confirmed=$child.HasExited -and $left.Count -eq 0
            $result.runs+=,$record
            Save-Report
            if (-not $record.sampled_cleanup_confirmed) { throw 'Owned process cleanup could not be confirmed.' }
        }
    }

    foreach ($count in @(500,2000)) {
        $fixture=Join-Path $Scratch "issues-$count.json"
        $tasks=@(for($i=1;$i -le $count;$i++){
            [ordered]@{key="DEMO-$i";summary="Synthetic issue $i";status='Open';status_category='new';issue_type='Task';priority='';updated='2026-12-25';children=@()}
        })
        [ordered]@{tasks=$tasks} | ConvertTo-Json -Depth 5 -Compress | Set-Content -LiteralPath $fixture -Encoding utf8NoBOM
        # ABBA on 500, reverse on 2K, same fixture/binaries/runner.
        $order=if($count -eq 500){@('gpui','webview','webview','gpui')}else{@('webview','gpui','gpui','webview')}
        $index=0
        foreach ($arm in $order) {
            $index++; $stage="observe-$count-$index-$arm"
            Observe-Arm $arm $(if($arm -eq 'gpui'){$gpuiExe}else{$webviewExe}) $count $fixture $index
        }
    }
    # No matched comparison if actual logical content/list geometry or DPI
    # differs between arms (window decorations can change the usable viewport).
    $matched=$true
    foreach ($count in @(500,2000)) {
        $stratum=@($result.runs|Where-Object {$_.issue_count -eq $count})
        if ($stratum.Count -ne 4) { throw 'Incomplete arm stratum.' }
        $reference=$stratum[0].ready_evidence
        $rows=@()
        foreach ($armRun in $stratum) {
            $observed=$armRun.ready_evidence
            $same=$true
            $target=$true
            foreach ($field in @('viewport_width','viewport_height','list_width','list_height')) {
                $expected=$result.target_viewport_logical_px[$field]
                if ([Math]::Abs([double]$observed[$field]-[double]$expected) -gt 1) { $target=$false }
            }
            foreach ($field in @('viewport_width','viewport_height','list_width','list_height','selected_row_height')) {
                if ([Math]::Abs([double]$observed[$field]-[double]$reference[$field]) -gt 1) { $same=$false }
            }
            if ([Math]::Abs([double]$observed.device_pixel_ratio-[double]$reference.device_pixel_ratio) -gt 0.01) { $same=$false }
            if (-not $same -or -not $target) { $matched=$false }
            $rows+=,[ordered]@{arm=$armRun.arm;order=$armRun.order;matched_reference=$same;matched_predefined_target=$target
                viewport_width=$observed.viewport_width;viewport_height=$observed.viewport_height
                list_width=$observed.list_width;list_height=$observed.list_height
                device_pixel_ratio=$observed.device_pixel_ratio;row_height=$observed.selected_row_height}
        }
        $result.viewport_comparisons+=,[ordered]@{issue_count=$count;arms=$rows}
    }
    $result.matched_viewport_stratum=$matched
    $result.outcome=if($matched){'verified_matched_geometry_fixture_observations'}else{'verified_fixture_observations_unmatched_viewport'}

} catch {
    $result.failure_stage=$stage
    $result.outcome='incomplete'
    Save-Report
    if ($stage.StartsWith('preflight-')) {
        Write-Host ("Preflight evidence: Windows={0}; architecture={1}; interactive={2}; TED={3}; GPUI={4}; GPUI lock={5}; TED lock={6}; GPUI status count={7}" -f $IsWindows,$result.architecture,$result.user_interactive,$result.ted_head,$result.actual_gpui_head,$result.actual_gpui_lock_sha256,$result.actual_ted_lock_sha256,$result.gpui_prebuild_status_count)
    }
    throw "Matched fixture pilot incomplete at $stage. See report (no superiority claim)."
}
Save-Report
