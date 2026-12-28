param(
    [Parameter(Mandatory)] [string] $InputDirectory,
    [Parameter(Mandatory)] [string] $Tag,
    [Parameter(Mandatory)] [string] $ManifestPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# ted-desktop is the windowless desktop starter: version only, no CLI. Sorted like `ls` in the C locale.
$tools = @('pist', 'radar', 'ted-desktop', 'ted')
$expected = @($tools | ForEach-Object { "$_.exe" })
$actual = @(Get-ChildItem -LiteralPath $InputDirectory -Force | Select-Object -ExpandProperty Name)
if ($actual.Count -ne $expected.Count -or (Compare-Object $expected $actual -CaseSensitive)) {
    throw 'Windows artifacts must contain exactly pist.exe, radar.exe, ted-desktop.exe and ted.exe.'
}

function Invoke-SmokeCommand([string] $Exe, [string] $Flag, [string] $HomeDirectory) {
    $start = [System.Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $Exe
    $start.ArgumentList.Add($Flag)
    $start.WorkingDirectory = $HomeDirectory
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    # Do not inherit runner credentials, application settings or proxy variables.
    $start.Environment.Clear()
    foreach ($name in @('SystemRoot', 'WINDIR', 'COMSPEC')) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($value) { $start.Environment[$name] = $value }
    }
    $start.Environment['PATH'] = Join-Path $env:SystemRoot 'System32'
    foreach ($name in @('HOME', 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'XDG_CONFIG_HOME', 'TMP', 'TEMP')) {
        $start.Environment[$name] = $HomeDirectory
    }

    $process = [System.Diagnostics.Process]::new()
    try {
        $process.StartInfo = $start
        if (-not $process.Start()) { throw "Could not launch $Exe $Flag." }
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(20000)) {
            $process.Kill($true)
            throw "Timed out starting $Exe $Flag."
        }
        $output = $stdout.GetAwaiter().GetResult().Trim()
        $detail = $stderr.GetAwaiter().GetResult().Trim()
        if ($process.ExitCode -ne 0) {
            throw "$Exe $Flag failed with exit code $($process.ExitCode): $detail"
        }
        return $output
    }
    finally {
        $process.Dispose()
    }
}

$root = Join-Path ([System.IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
$manifest = [System.Collections.Generic.List[string]]::new()
$firewallRules = [System.Collections.Generic.List[string]]::new()

try {
    foreach ($name in $tools) {
        $file = "$name.exe"
        $source = Join-Path $InputDirectory $file
        $exe = Join-Path $root $file
        Copy-Item -LiteralPath $source -Destination $exe
        $hash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
        $rule = "rocket-science-smoke-$([Guid]::NewGuid().ToString('N'))"
        New-NetFirewallRule -Name $rule -DisplayName $rule -Program $exe -Direction Outbound -Action Block -Profile Any | Out-Null
        $firewallRules.Add($rule)

        # No-arg startup opens GUIs or launches a daemon. These documentation paths exit
        # before loading tool configuration, contacting systems, or checking updates.
        $crate = if ($name -eq 'ted-desktop') { 'ted' } else { $name }
        $manifestSource = Join-Path $PSScriptRoot "../../$crate/Cargo.toml"
        $packageVersion = [Regex]::Match((Get-Content -LiteralPath $manifestSource -Raw), '(?m)^version\s*=\s*"([^"]+)"')
        if (-not $packageVersion.Success) { throw "No package version found for $name." }
        $version = Invoke-SmokeCommand $exe '--version' $root
        $expectedVersion = "$name $($packageVersion.Groups[1].Value) ($Tag)"
        if ($version -cne $expectedVersion) { throw "Expected '$expectedVersion' for $file, got '$version'." }
        if ($name -eq 'ted-desktop') {
            # Windows GUI subsystem: must not own a console, and must be a different file than ted.exe.
            $bytes = [IO.File]::ReadAllBytes($exe)
            $peOffset = [BitConverter]::ToInt32($bytes, 0x3C)
            $subsystem = [BitConverter]::ToUInt16($bytes, $peOffset + 24 + 68)
            if ($subsystem -ne 2) { throw "ted-desktop.exe must use the Windows GUI subsystem (2), got $subsystem." }
            Write-Host "Verified $version (GUI subsystem)."
            $manifest.Add("$hash  $file")
            continue
        }
        $help = Invoke-SmokeCommand $exe '--help' $root
        # Clap can use argv[0] for Usage (e.g. pist.exe or ted.exe on Windows),
        # even though its version string uses the canonical tool name.
        $usagePattern = '(?im)^Usage:\s+' + [Regex]::Escape($name) + '(?:\.exe)?(?:\s|$)'
        if ($help -notmatch $usagePattern) {
            throw "Missing usage output for $file."
        }
        if ($help -notmatch '(?im)^\s+manual(?:\s|$)') {
            throw "Missing manual command in CLI help for $file."
        }
        $manual = Invoke-SmokeCommand $exe 'manual' $root
        if ($manual.Length -lt 500 -or $manual -notmatch ('(?:\A|\n)#\s+' + [Regex]::Escape($name) + '\s+Manual(?:\s|$)')) {
            throw "Missing embedded manual content for $file."
        }
        if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant() -cne $hash) {
            throw "$file changed while being checked."
        }
        Write-Host "Verified $version startup, CLI help and embedded manual."
        $manifest.Add("$hash  $file")
    }

    $manifestText = ($manifest -join "`n") + "`n"
    [IO.File]::WriteAllText([IO.Path]::GetFullPath($ManifestPath), $manifestText, [Text.UTF8Encoding]::new($false))
}
finally {
    foreach ($rule in $firewallRules) {
        Remove-NetFirewallRule -Name $rule -ErrorAction Continue
    }
    Remove-Item -LiteralPath $root -Recurse -Force
}
