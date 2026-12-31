#Requires -Version 7.4
param([Parameter(Mandatory)] [string] $Setup)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
# A second instance toggles the first. A fresh profile also clears the Run value.
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
if ((Get-Process snaplauncher -ErrorAction Ignore) -or
    (Get-ItemProperty $run -Name SnapLauncher -ErrorAction Ignore)) {
    throw 'Test from an account without a running or auto-starting SnapLauncher.'
}

$temp = [IO.Directory]::CreateTempSubdirectory('SnapLauncher-').FullName
$exe = Join-Path $temp 'snaplauncher.exe'
$app = $null
try {
    # Do not run the installer: it would replace an existing installation.
    7z.exe e -y "-o$temp" $Setup snaplauncher.exe | Out-Null
    $profileDir = New-Item -ItemType Directory -Path "$temp/SnapLauncher"
    @{ clipboard = @{ enabled = $false }; file_roots = @($profileDir.FullName) } |
        ConvertTo-Json | Set-Content "$profileDir/config.json"
    $app = Start-Process $exe -PassThru -WorkingDirectory $temp -Environment @{
        APPDATA = $temp
        SNAPLAUNCHER_SHOW = '1'
    }
    $timeout = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        if ($app.WaitForExit(100)) {
            throw ('Packaged launcher exited during startup: 0x{0:X8}' -f $app.ExitCode)
        }
        $app.Refresh()
        if ($app.MainWindowTitle -eq 'SnapLauncher' -and $app.Responding) { break }
        if ($timeout.Elapsed.TotalSeconds -ge 20) { throw 'No responsive SnapLauncher window' }
    }
    if ($app.WaitForExit(1000)) {
        throw ('Packaged launcher exited after opening: 0x{0:X8}' -f $app.ExitCode)
    }
} finally {
    if ($app) {
        if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
        $app.Dispose()
        $gpu = 'HKCU:\Software\Microsoft\DirectX\UserGpuPreferences'
        Remove-ItemProperty -LiteralPath $gpu -Name $exe -ErrorAction Ignore
    }
    Remove-Item -LiteralPath $temp -Recurse -Force
}
