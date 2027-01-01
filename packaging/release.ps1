#Requires -Version 7.4
[CmdletBinding()]
param([switch] $Publish, [switch] $SkipSetupTest)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location "$PSScriptRoot/.."

function Get-InnoCompiler {
    $existing = Get-Command ISCC.exe -ErrorAction Ignore
    if ($existing) { return $existing.Source }
    # Pinned upstream release, matching WCleaner's verified compiler download.
    $innoVersion = '6.7.3'
    $digest = '9c73c3bae7ed48d44112a0f48e66742c00090bdb5bef71d9d3c056c66e97b732'
    $tool = Join-Path ([IO.Path]::GetTempPath()) "snaplauncher-inno-$innoVersion"
    $iscc = Join-Path $tool 'ISCC.exe'
    if (-not (Test-Path -LiteralPath $iscc -PathType Leaf)) {
        New-Item -ItemType Directory -Path $tool -Force | Out-Null
        $installer = Join-Path $tool "innosetup-$innoVersion.exe"
        Invoke-WebRequest -Uri "https://github.com/jrsoftware/issrc/releases/download/is-6_7_3/innosetup-$innoVersion.exe" -OutFile $installer
        if ((Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash.ToLowerInvariant() -ne $digest) {
            throw 'Pinned Inno Setup compiler download hash did not match upstream'
        }
        $process = Start-Process -FilePath $installer -ArgumentList @(
            '/SP-', '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', "/DIR=`"$tool`""
        ) -Wait -PassThru
        if ($process.ExitCode -ne 0) { throw "Inno Setup compiler install failed ($($process.ExitCode))" }
    }
    if (-not (Test-Path -LiteralPath $iscc -PathType Leaf)) { throw 'Verified compiler did not supply ISCC.exe' }
    return $iscc
}

function Get-VersionChangelog([string] $Version) {
    $inSection = $false
    $lines = [Collections.Generic.List[string]]::new()
    foreach ($line in Get-Content -LiteralPath 'CHANGELOG.md') {
        if ($line -match '^##\s+\[?v?([0-9]+\.[0-9]+\.[0-9]+)\]?') {
            if ($inSection) { break }
            if ($Matches[1] -eq $Version) { $inSection = $true; continue }
        } elseif ($inSection) {
            $lines.Add($line)
        }
    }
    $text = ($lines -join "`n").Trim()
    if (-not $text) { throw "CHANGELOG.md has no section for $Version" }
    return $text
}

$target = 'x86_64-pc-windows-msvc'
$metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
$version = ($metadata.packages | Where-Object name -eq snaplauncher).version
$setup = "target/$target/dist/SnapLauncher-Setup-$version.exe"

if ($Publish) {
    $commit = git rev-parse HEAD
    if (git status --porcelain) { throw 'Commit your changes first' }
    $tags = gh release list --limit 1000 --json tagName --jq '.[].tagName'
    if ($tags -contains "v$version") { throw "v$version is already released: raise the version first" }
    gh api "repos/{owner}/{repo}/commits/$commit" --silent
}

cargo test --locked -p snap-core
# Windows 10 and 11 need not have the Visual C++ redistributable installed.
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static'
    "--remap-path-prefix=$HOME\.cargo\registry\src=deps"
    "--remap-path-prefix=$PWD=."
) -join "`u{1f}"
cargo build --locked --profile dist --target $target --target-dir target -p snaplauncher

$dist = (Resolve-Path "target/$target/dist").Path
$changelog = Get-VersionChangelog $version
$changelogPath = Join-Path $dist 'CHANGELOG.txt'
$notesPath = Join-Path $dist "RELEASE_NOTES-$version.md"
[IO.File]::WriteAllText($changelogPath, $changelog + "`n", [Text.UTF8Encoding]::new($true))
[IO.File]::WriteAllText($notesPath, $changelog + "`n", [Text.UTF8Encoding]::new($false))
try {
    $iscc = Get-InnoCompiler
    & $iscc "/DAppVersion=$version" "/DDist=$dist" "/DChangelogFile=$changelogPath" (Join-Path $PSScriptRoot 'setup.iss')
    if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { throw 'Inno Setup did not produce the installer' }
} finally {
    Remove-Item -LiteralPath $changelogPath -ErrorAction Ignore
}
if (-not $SkipSetupTest) {
    & "$PSScriptRoot/test-setup.ps1" -Setup $setup
    Write-Host "Verified $setup"
} else {
    Write-Host "Built $setup"
}

if ($Publish) {
    try {
        gh release create "v$version" $setup --target $commit --title "SnapLauncher $version" --notes-file $notesPath
    } finally {
        Remove-Item -LiteralPath $notesPath -ErrorAction Ignore
    }
} else {
    Remove-Item -LiteralPath $notesPath -ErrorAction Ignore
}
