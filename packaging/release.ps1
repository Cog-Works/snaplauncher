#Requires -Version 7.4
[CmdletBinding()]
param([switch] $Publish, [switch] $SkipSetupTest)

# Builds the dist exe, code-signs it when credentials exist, compiles the Inno
# Setup installer, generates the winget and Scoop manifests for this release,
# optionally runs test-setup.ps1, and optionally publishes the GitHub release.
#
# Code signing (environment variables, normally repository secrets):
#   SIGN_PFX_BASE64   Base64-encoded PKCS#12 (.pfx) code-signing certificate.
#   SIGN_PFX_PASSWORD Password for that .pfx.
# When both are set, snaplauncher.exe is signed with signtool before Inno
# packages it, the installer is signed after Inno builds it, both get an
# RFC 3161 SHA-256 timestamp, and both are verified with `signtool verify /pa`.
# Any signing or verification failure fails the build. When either variable is
# missing, the build prints a warning and continues with an unsigned output.
#
# Release manifests are rendered from the templates in packaging/winget/ and
# packaging/scoop/ into target/<target>/dist/winget/ and dist/scoop/. The
# placeholders {{VERSION}}, {{URL}} and {{SHA256}} are replaced with the
# workspace version, the GitHub release download URL and the installer's
# SHA-256.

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

function Get-SignTool {
    $existing = Get-Command signtool.exe -ErrorAction Ignore
    if ($existing) { return $existing.Source }
    $roots = [Collections.Generic.List[string]]::new()
    foreach ($base in @(${env:ProgramFiles(x86)}, $env:ProgramFiles)) {
        if ($base) { $roots.Add((Join-Path $base 'Windows Kits\10\bin')) }
    }
    if ($env:WindowsSdkDir) { $roots.Add((Join-Path $env:WindowsSdkDir 'bin')) }
    foreach ($root in $roots) {
        if (-not (Test-Path -LiteralPath $root -PathType Container)) { continue }
        $versions = Get-ChildItem -LiteralPath $root -Directory -ErrorAction Ignore | Sort-Object {
            $parsed = $null
            if ([version]::TryParse($_.Name, [ref]$parsed)) { $parsed } else { [version]'0.0.0.0' }
        } -Descending
        foreach ($versionDir in $versions) {
            $candidate = Join-Path $versionDir.FullName 'x64\signtool.exe'
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
        }
    }
    throw 'signtool.exe was not found. Install the Windows SDK signing tools or add signtool.exe to PATH.'
}

function Invoke-CodeSign {
    param(
        [Parameter(Mandatory)] [string] $SignTool,
        [Parameter(Mandatory)] [string] $PfxPath,
        [Parameter(Mandatory)] [string] $Password,
        [Parameter(Mandatory)] [string] $File
    )
    try {
        & $SignTool sign /fd SHA256 /f $PfxPath /p $Password /tr 'http://timestamp.digicert.com' /td SHA256 $File
        if ($LASTEXITCODE -ne 0) { throw "signtool sign exited with $LASTEXITCODE" }
        & $SignTool verify /pa $File
        if ($LASTEXITCODE -ne 0) { throw "signtool verify exited with $LASTEXITCODE" }
    } catch {
        throw "Code signing failed for ${File}: $($_.Exception.Message)"
    }
}

function New-PackageManifests {
    param(
        [Parameter(Mandatory)] [string] $Dist,
        [Parameter(Mandatory)] [string] $Version,
        [Parameter(Mandatory)] [string] $SetupPath
    )
    $sha256 = (Get-FileHash -LiteralPath $SetupPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $url = "https://github.com/Cog-Works/snaplauncher/releases/download/v$Version/SnapLauncher-Setup-$Version.exe"
    $tokens = [ordered]@{ '{{VERSION}}' = $Version; '{{URL}}' = $url; '{{SHA256}}' = $sha256 }
    $render = {
        param([string] $Path)
        $content = [IO.File]::ReadAllText($Path)
        foreach ($token in $tokens.Keys) { $content = $content.Replace($token, $tokens[$token]) }
        if ($content -match '\{\{[A-Z0-9_]+\}\}') {
            throw "Unreplaced placeholder $($Matches[0]) in template $Path"
        }
        return $content
    }

    $wingetTemplateDir = Join-Path $PSScriptRoot 'winget'
    $wingetTemplates = @(Get-ChildItem -LiteralPath $wingetTemplateDir -Filter '*.yaml' -File | Sort-Object Name)
    if ($wingetTemplates.Count -lt 3) {
        throw "Expected winget manifest templates in $wingetTemplateDir"
    }
    $wingetDir = Join-Path $Dist 'winget'
    New-Item -ItemType Directory -Path $wingetDir -Force | Out-Null
    $outputs = [Collections.Generic.List[string]]::new()
    foreach ($template in $wingetTemplates) {
        $output = Join-Path $wingetDir $template.Name
        [IO.File]::WriteAllText($output, (& $render $template.FullName), [Text.UTF8Encoding]::new($false))
        $outputs.Add($output)
    }

    $scoopTemplate = Join-Path $PSScriptRoot 'scoop\snaplauncher.json'
    if (-not (Test-Path -LiteralPath $scoopTemplate -PathType Leaf)) {
        throw "Missing Scoop manifest template $scoopTemplate"
    }
    $scoopContent = & $render $scoopTemplate
    # Fail at packaging time rather than shipping a malformed manifest.
    $null = $scoopContent | ConvertFrom-Json
    $scoopDir = Join-Path $Dist 'scoop'
    New-Item -ItemType Directory -Path $scoopDir -Force | Out-Null
    $scoopOutput = Join-Path $scoopDir 'snaplauncher.json'
    [IO.File]::WriteAllText($scoopOutput, $scoopContent, [Text.UTF8Encoding]::new($false))
    $outputs.Add($scoopOutput)

    return $outputs.ToArray()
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

$signPfxBase64 = $env:SIGN_PFX_BASE64
$signPfxPassword = $env:SIGN_PFX_PASSWORD
$signing = $false
$signTool = $null
$pfxBytes = $null
if ([string]::IsNullOrWhiteSpace($signPfxBase64) -and [string]::IsNullOrWhiteSpace($signPfxPassword)) {
    Write-Warning 'Code signing skipped: SIGN_PFX_BASE64 and SIGN_PFX_PASSWORD are not set. Building an unsigned release.'
} elseif ([string]::IsNullOrWhiteSpace($signPfxBase64) -or [string]::IsNullOrWhiteSpace($signPfxPassword)) {
    Write-Warning 'Code signing skipped: set both SIGN_PFX_BASE64 and SIGN_PFX_PASSWORD to sign releases. Building an unsigned release.'
} else {
    $signing = $true
    $signTool = Get-SignTool
    try {
        $pfxBytes = [Convert]::FromBase64String($signPfxBase64.Trim())
    } catch {
        throw 'SIGN_PFX_BASE64 is not valid base64.'
    }
    Write-Host "Code signing enabled: $signTool"
}

$target = 'x86_64-pc-windows-msvc'
$metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
$version = ($metadata.packages | Where-Object name -eq snaplauncher).version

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
$setup = Join-Path $dist "SnapLauncher-Setup-$version.exe"
$exe = Join-Path $dist 'snaplauncher.exe'
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Build did not produce snaplauncher.exe' }
$changelog = Get-VersionChangelog $version
$changelogPath = Join-Path $dist 'CHANGELOG.txt'
$notesPath = Join-Path $dist "RELEASE_NOTES-$version.md"
[IO.File]::WriteAllText($changelogPath, $changelog + "`n", [Text.UTF8Encoding]::new($true))
[IO.File]::WriteAllText($notesPath, $changelog + "`n", [Text.UTF8Encoding]::new($false))
$pfxDir = $null
try {
    if ($signing) {
        $pfxDir = Join-Path ([IO.Path]::GetTempPath()) ("snaplauncher-sign-" + [Guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $pfxDir -Force | Out-Null
        $pfxPath = Join-Path $pfxDir 'release.pfx'
        [IO.File]::WriteAllBytes($pfxPath, $pfxBytes)
        # Sign the exe before Inno packages it, so the installed copy is signed too.
        Invoke-CodeSign -SignTool $signTool -PfxPath $pfxPath -Password $signPfxPassword -File $exe
    }
    $iscc = Get-InnoCompiler
    & $iscc "/DAppVersion=$version" "/DDist=$dist" "/DChangelogFile=$changelogPath" (Join-Path $PSScriptRoot 'setup.iss')
    if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { throw 'Inno Setup did not produce the installer' }
    Remove-Item -LiteralPath $changelogPath -ErrorAction Ignore
    if ($signing) {
        Invoke-CodeSign -SignTool $signTool -PfxPath $pfxPath -Password $signPfxPassword -File $setup
    }
    # The window people see. It embeds the Inno Setup installer above and
    # starts it without its own pages when updating or installing.
    $env:SNAPLAUNCHER_INNER_SETUP = $setup
    cargo build --locked --profile dist --target $target --target-dir target -p snaplauncher-setup
    Remove-Item Env:SNAPLAUNCHER_INNER_SETUP -ErrorAction Ignore
    $window = Join-Path $dist 'snaplauncher-setup.exe'
    if (-not (Test-Path -LiteralPath $window -PathType Leaf)) { throw 'Cargo did not produce the SnapLauncher setup window' }
    Copy-Item -LiteralPath $window -Destination $setup -Force
    Remove-Item -LiteralPath $window -ErrorAction Ignore
    if ($signing) {
        Invoke-CodeSign -SignTool $signTool -PfxPath $pfxPath -Password $signPfxPassword -File $setup
    }
    $manifestFiles = @(New-PackageManifests -Dist $dist -Version $version -SetupPath $setup)

    if (-not $SkipSetupTest) {
        & "$PSScriptRoot/test-setup.ps1" -Setup $setup
        Write-Host "Verified $setup"
    } else {
        Write-Host "Built $setup"
    }

    if ($Publish) {
        gh release create "v$version" $setup $manifestFiles --target $commit --title "SnapLauncher $version" --notes-file $notesPath
    }
} finally {
    Remove-Item Env:SNAPLAUNCHER_INNER_SETUP -ErrorAction Ignore
    if ($pfxDir) { Remove-Item -LiteralPath $pfxDir -Recurse -Force -ErrorAction Ignore }
    Remove-Item -LiteralPath $changelogPath -ErrorAction Ignore
    Remove-Item -LiteralPath $notesPath -ErrorAction Ignore
}
