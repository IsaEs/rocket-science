# Developer-only. Execute on an isolated Windows runner, not a production VDI.
# This is one launch observation of an unmodified official sample, NOT a
# native presentation or TED performance measurement.
param(
    [Parameter(Mandatory)][string] $Source,
    [Parameter(Mandatory)][string] $Scratch,
    [Parameter(Mandatory)][string] $Report
)
$ErrorActionPreference = 'Stop'
$PinnedCommit = 'dae5f99965b8da7f845223060411f6ad9058de72'
$PinnedLock = '2a749f4339da8908907e2d3e88ab28f15edab8b24cd5cda210289f7370607944'
$PinnedSample = '77c297abc247ac444483944a4517eccfddccf01a3e2c4a260b022f4609075872'
$PinnedRust = '1.100.0'
$Source = (Resolve-Path -LiteralPath $Source).Path
$Scratch = [IO.Path]::GetFullPath($Scratch)
$Report = [IO.Path]::GetFullPath($Report)
if (Test-Path -LiteralPath $Scratch) { throw 'Use a new disposable scratch directory.' }
if (Test-Path -LiteralPath $Report) { throw 'Do not overwrite prior evidence.' }
$null = New-Item -ItemType Directory -Path $Scratch
$null = New-Item -ItemType Directory -Force -Path (Split-Path $Report -Parent)
$result = [ordered]@{
    schema = 'gpui.windows.launch-probe.v1'
    scope = 'official_sample_launch_observation_not_ted_ab'
    source_commit = $PinnedCommit
    actual_source_commit = $null
    expected_lock_sha256 = $PinnedLock
    actual_lock_sha256 = $null
    rust_toolchain = $PinnedRust
    rustc = $null
    windows = [Environment]::OSVersion.VersionString
    process_architecture = [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString()
    user_interactive = [Environment]::UserInteractive
    sample = 'hello_world'
    expected_sample_sha256 = $PinnedSample
    sample_sha256 = $null
    source_prebuild_status_count = $null
    source_postbuild_status_count = $null
    configuration = 'release'
    build_target = 'x86_64-pc-windows-msvc'
    sdk_fxc_found = $false
    fetch_exit = $null
    build_exit = $null
    build_elapsed_ms = $null
    sample_exe_sha256 = $null
    source_unchanged = $false
    child_cleanup_confirmed = $false
    window_observed = $false
    launch_to_window_observation_ms = $null
    root_process_private_bytes_max_sampled = $null
    root_process_cpu_delta_ms = $null
    idle_sample_duration_ms = $null
    idle_sample_count = 0
    idle_samples = @()
    outcome = 'not_started'
    failure_stage = $null
    native_frame_verified = $false
    gpu_mode_verified = $false
    vdi_verified = $false
    comparable_ted_measurement = $false
    production_migration_authorized = $false
}
function Save-Evidence {
    $result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $Report -Encoding utf8
}
Save-Evidence
$child = $null
$stage = 'source_commit'
try {
    $result.actual_source_commit = (& git -C $Source rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0 -or $result.actual_source_commit -ne $PinnedCommit) {
        throw 'Pinned GPUI source identity verification failed.'
    }
    $stage = 'source_lock'
    $result.actual_lock_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $Source 'Cargo.lock')).Hash.ToLowerInvariant()
    if ($result.actual_lock_sha256 -ne $PinnedLock) { throw 'Pinned lockfile mismatch.' }
    $stage = 'source_clean'
    $status = @(& git -C $Source status --porcelain=v1 --untracked-files=all)
    $statusExit = $LASTEXITCODE
    $result.source_prebuild_status_count = $status.Count
    if ($statusExit -ne 0 -or $status.Count -ne 0) { throw 'Upstream checkout not clean.' }
    & git -C $Source diff --quiet HEAD --
    if ($LASTEXITCODE -ne 0) { throw 'Upstream staged or tracked tree differs from pinned commit.' }
    $stage = 'source_sample'
    $result.sample_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $Source 'crates/gpui/examples/hello_world.rs')).Hash.ToLowerInvariant()
    if ($result.sample_sha256 -ne $PinnedSample) { throw 'Pinned official sample mismatch.' }
    Save-Evidence

    $stage = 'toolchain'
    if (-not $IsWindows -or $result.process_architecture -ne 'X64') { throw 'Windows x64 runner required.' }
    Push-Location $Source
    try {
        $result.rustc = (& rustc -vV) -join "`n"
        if ($LASTEXITCODE -ne 0 -or $result.rustc -notmatch 'release: 1\.100\.0' -or
            $result.rustc -notmatch 'host: x86_64-pc-windows-msvc') { throw 'Exact MSVC Rust toolchain unavailable.' }
        # No SDK installation or environment changes to a user's machine.
        $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
        if (Test-Path -LiteralPath $kits) {
            $found = @(Get-ChildItem -LiteralPath $kits -Directory | ForEach-Object {
                Join-Path $_.FullName 'x64\fxc.exe'
            } | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf })
            $result.sdk_fxc_found = $found.Count -gt 0
        }
        Save-Evidence

        $env:CARGO_TARGET_DIR = Join-Path $Scratch 'target'
        $env:CARGO_BUILD_JOBS = '2'
        $env:CARGO_INCREMENTAL = '0'
        $env:GIT_CONFIG_GLOBAL = 'NUL'
        $env:GIT_CONFIG_NOSYSTEM = '1'
        $env:GIT_TERMINAL_PROMPT = '0'
        $stage = 'fetch'
        $result.outcome = 'fetch_started'
        Save-Evidence
        # Network only for the official source and locked public dependencies;
        # cargo --offline below prohibits subsequent Cargo dependency fetches.
        & cargo fetch --locked --target x86_64-pc-windows-msvc
        $result.fetch_exit = $LASTEXITCODE
        if ($result.fetch_exit -ne 0) { throw 'Pinned dependency fetch failed.' }
        $stage = 'build'
        $result.outcome = 'build_started'
        Save-Evidence
        $buildTimer = [Diagnostics.Stopwatch]::StartNew()
        & cargo build --offline --locked --release --target x86_64-pc-windows-msvc -p gpui --example hello_world
        $result.build_exit = $LASTEXITCODE
        $result.build_elapsed_ms = [Math]::Round($buildTimer.Elapsed.TotalMilliseconds, 2)
        $after = @(& git -C $Source status --porcelain=v1 --untracked-files=all)
        $statusExit = $LASTEXITCODE
        $result.source_postbuild_status_count = $after.Count
        & git -C $Source diff --quiet HEAD --
        $treeExit = $LASTEXITCODE
        $result.source_unchanged = ($statusExit -eq 0 -and $after.Count -eq 0 -and $treeExit -eq 0)
        Save-Evidence
        if ($result.build_exit -ne 0 -or -not $result.source_unchanged) { throw 'Official release example build or unchanged-source check failed.' }
    } finally { Pop-Location }

    $stage = 'launch'
    $result.outcome = 'launch_started'
    Save-Evidence
    $exe = Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc/release/examples/hello_world.exe'
    $result.sample_exe_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $exe).Hash.ToLowerInvariant()
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $child = Start-Process -FilePath $exe -WorkingDirectory $Scratch -PassThru
    $identity = $child.StartTime
    while ($timer.Elapsed.TotalSeconds -lt 20) {
        $child.Refresh()
        if ($child.HasExited) { break }
        if ($child.StartTime -eq $identity -and $child.MainWindowHandle -ne [IntPtr]::Zero -and $child.Responding) {
            $result.window_observed = $true
            $result.launch_to_window_observation_ms = [Math]::Round($timer.Elapsed.TotalMilliseconds, 2)
            break
        }
        Start-Sleep -Milliseconds 100
    }
    if (-not $result.window_observed) {
        # A non-interactive runner, renderer failure or slow start can all
        # explain this. Do not label any of them GPU-disabled VDI evidence.
        $result.outcome = 'built_window_not_observed'
    } else {
        $stage = 'single_process_idle_diagnostic'
        $sampleTimer = [Diagnostics.Stopwatch]::StartNew()
        $cpu0 = $child.TotalProcessorTime.TotalMilliseconds
        $samples = [Collections.Generic.List[object]]::new()
        while ($sampleTimer.Elapsed.TotalSeconds -lt 10) {
            $child.Refresh()
            if ($child.HasExited -or $child.StartTime -ne $identity) { break }
            $samples.Add([ordered]@{
                elapsed_ms = [Math]::Round($sampleTimer.Elapsed.TotalMilliseconds, 2)
                private_bytes = $child.PrivateMemorySize64
            })
            Start-Sleep -Milliseconds 250
        }
        $result.idle_sample_count = $samples.Count
        $result.idle_samples = @($samples.ToArray())
        $child.Refresh()
        if (-not $child.HasExited -and $child.StartTime -eq $identity -and $samples.Count -gt 0) {
            $result.idle_sample_duration_ms = [Math]::Round($sampleTimer.Elapsed.TotalMilliseconds, 2)
            $result.root_process_private_bytes_max_sampled = (($samples | ForEach-Object { $_["private_bytes"] }) | Measure-Object -Maximum).Maximum
            $result.root_process_cpu_delta_ms = [Math]::Round($child.TotalProcessorTime.TotalMilliseconds - $cpu0, 2)
            $result.outcome = 'window_observed_root_process_diagnostic'
        } else { $result.outcome = 'window_observed_idle_incomplete' }
    }
} catch {
    $result.failure_stage = $stage
    $result.outcome = 'blocked_or_failed'
    # Keep output generic; no report error text, system paths or credentials.
    Write-Warning "GPUI launch probe stopped at $stage."
} finally {
    if ($null -ne $child) {
        try {
            if (-not $child.HasExited -and $child.StartTime -eq $identity) {
                $null = $child.CloseMainWindow()
                if (-not $child.WaitForExit(3000)) {
                    $child.Kill($true)
                    $null = $child.WaitForExit(3000)
                }
            }
            $result.child_cleanup_confirmed = $child.HasExited
        } catch { Write-Warning 'Could not confirm fixture child cleanup.' }
        $child.Dispose()
    }
    Save-Evidence
}
Write-Host "Result: $($result.outcome). Diagnostic only; no native frame or TED A/B claim."
if ($result.outcome -eq 'blocked_or_failed') { exit 1 }
