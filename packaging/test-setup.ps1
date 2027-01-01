#Requires -Version 7.4
param([Parameter(Mandatory)] [string] $Setup)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
# Installing over an existing copy would replace it, so this test must run on
# an account without SnapLauncher installed or auto-starting.
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$legacyKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapLauncher'
$innoKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{B4E7F1C2-3A5D-4E8B-9C1F-2D6A8B0E5F71}_is1'
$installedExe = Join-Path $env:LOCALAPPDATA 'Programs\SnapLauncher\snaplauncher.exe'
if ((Get-Process snaplauncher -ErrorAction Ignore) -or
    (Test-Path $installedExe) -or
    (Test-Path $legacyKey) -or
    (Test-Path $innoKey) -or
    (Get-ItemProperty $run -Name SnapLauncher -ErrorAction Ignore)) {
    throw 'Test from an account without SnapLauncher installed, running or set to launch at login.'
}

$temp = [IO.Directory]::CreateTempSubdirectory('SnapLauncher-').FullName
$installDir = Join-Path $temp 'app'
$exe = Join-Path $installDir 'snaplauncher.exe'
$app = $null
try {
    $setupProcess = Start-Process -FilePath $Setup -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART',
        "/DIR=`"$installDir`"", '/NOICONS'
    ) -Wait -PassThru
    if ($setupProcess.ExitCode -ne 0) {
        throw ('Setup exited with {0}' -f $setupProcess.ExitCode)
    }
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw 'Setup did not install snaplauncher.exe'
    }

    $profileDir = New-Item -ItemType Directory -Path "$temp/SnapLauncher"
    @{ clipboard = @{ enabled = $false }; file_roots = @($profileDir.FullName) } |
        ConvertTo-Json | Set-Content "$profileDir/config.json"
    $app = Start-Process $exe -PassThru -WorkingDirectory $installDir -Environment @{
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
    }
    $uninstaller = Join-Path $installDir 'unins000.exe'
    if (Test-Path -LiteralPath $uninstaller -PathType Leaf) {
        $uninstall = Start-Process -FilePath $uninstaller -ArgumentList @(
            '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
        ) -Wait -PassThru
        if ($uninstall.ExitCode -ne 0) { Write-Warning "Uninstall exited with $($uninstall.ExitCode)" }
    }
    Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction Ignore
}
