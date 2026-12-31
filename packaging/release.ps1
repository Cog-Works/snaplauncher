#Requires -Version 7.4
[CmdletBinding()]
param([switch] $Publish)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location "$PSScriptRoot/.."
$env:PATH += ";${env:ProgramFiles(x86)}\NSIS;$env:ProgramFiles\7-Zip"
Get-Command makensis.exe, 7z.exe | Out-Null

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
makensis.exe /V2 "/DVERSION=$version" packaging/setup.nsi
& "$PSScriptRoot/test-setup.ps1" -Setup $setup
Write-Host "Verified $setup"

if ($Publish) {
    gh release create "v$version" $setup --target $commit --title "SnapLauncher $version" --generate-notes
}
