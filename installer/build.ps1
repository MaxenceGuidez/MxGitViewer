# Builds the application and its installer, in target\installer. GitHub publishes it: .github\workflows\release.yml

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

Push-Location $root
try {
    cargo build --release
    Assert-Success 'cargo build'
    & $compiler /Qp "/DVersion=$version" "/DSource=$target\release\mx-git-viewer.exe" "/O$target\installer" "$PSScriptRoot\setup.iss"
    Assert-Success 'The installer'
    Write-Host "Built $(Join-Path $target 'installer\MxGitViewer-Setup.exe'), version $version"
}
finally {
    Pop-Location
}
