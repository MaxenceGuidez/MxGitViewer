# Builds the application and its installer, in target\installer. -Publish also puts it on GitHub as a new version.
param(
    # Text of the release, shown in the settings of the application
    [string]$Notes,
    [switch]$Publish
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$target = Join-Path $root 'target'

function Assert-Success([string]$Step) {
    if ($LASTEXITCODE -ne 0) { throw "$Step failed" }
}

$compiler = @("$env:LOCALAPPDATA\Programs", ${env:ProgramFiles}, ${env:ProgramFiles(x86)}) |
    ForEach-Object { Join-Path $_ 'Inno Setup 7\ISCC.exe' } |
    Where-Object { Test-Path $_ } |
    Select-Object -First 1
if (-not $compiler) { throw 'Inno Setup 7 is missing: winget install JRSoftware.InnoSetup.7' }

$version = [regex]::Match((Get-Content (Join-Path $root 'Cargo.toml') -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
$tag = "v$version"

Push-Location $root
try {
    if ($Publish) {
        if (-not $Notes) { throw 'Tell what is new with -Notes' }
        if (git status --porcelain) { throw 'Commit your changes first' }
        git fetch --quiet --tags origin
        Assert-Success 'git fetch'
        if (git tag --list $tag) { throw "$tag exists already: change the version in Cargo.toml" }
        if ((git rev-parse HEAD) -ne (git rev-parse '@{upstream}')) { throw 'Push your commits first' }
    }

    cargo build --release
    Assert-Success 'cargo build'
    & $compiler /Qp "/DVersion=$version" "/DSource=$target\release\mx-git-viewer.exe" "/O$target\installer" "$PSScriptRoot\setup.iss"
    Assert-Success 'The installer'
    $setup = Join-Path $target 'installer\MxGitViewer-Setup.exe'
    Write-Host "Built $setup, version $version"

    if ($Publish) {
        gh release create $tag $setup --title "MxGitViewer $version" --notes $Notes --target (git rev-parse HEAD)
        Assert-Success 'gh release create'
    }
}
finally {
    Pop-Location
}
