# Builds the plugin with the compiler and the libraries of an installed JetBrains IDE: nothing to download.
param(
    [string] $Ide = "$env:LOCALAPPDATA\Programs\WebStorm"
)

$ErrorActionPreference = 'Stop'
[string] $source = Join-Path $PSScriptRoot 'src\main'
[string] $build = Join-Path $PSScriptRoot 'build'
[string] $classes = Join-Path $build 'classes'
[string] $compiler = Join-Path $Ide 'jbr\bin\javac.exe'
if (-not (Test-Path $compiler)) { throw "No compiler in $Ide. Pass the directory of an IDE with -Ide." }

if (Test-Path $build) { Remove-Item $build -Recurse -Force }
New-Item -ItemType Directory $classes | Out-Null

[string[]] $directories = @('lib', 'lib\modules', 'plugins\platform-vcs-plugin\lib', 'plugins\platform-vcs-plugin\lib\modules')
[string] $classpath = ($directories | ForEach-Object { Join-Path $Ide "$_\*" }) -join ';'
[string[]] $files = Get-ChildItem $source -Recurse -Filter *.java | ForEach-Object { $_.FullName }
& $compiler --release 21 -encoding UTF-8 -Xlint:all,-classfile,-processing,-path -proc:none -cp $classpath -d $classes $files
if ($LASTEXITCODE -ne 0) { throw 'The plugin does not compile.' }
Copy-Item (Join-Path $source 'resources\*') $classes -Recurse

Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem

# entries of an archive need forward slashes, which Windows PowerShell does not write
function New-Archive([string] $Directory, [string] $Target, [string] $Prefix) {
    $archive = [System.IO.Compression.ZipFile]::Open($Target, 'Create')
    try {
        foreach ($file in Get-ChildItem $Directory -Recurse -File) {
            [string] $name = $Prefix + $file.FullName.Substring($Directory.Length + 1).Replace('\', '/')
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file.FullName, $name) | Out-Null
        }
    }
    finally {
        $archive.Dispose()
    }
}

[string] $library = Join-Path $build 'mx-git-viewer-link\lib'
New-Item -ItemType Directory $library | Out-Null
New-Archive $classes (Join-Path $library 'mx-git-viewer-link.jar') ''
[string] $archive = Join-Path $build 'mx-git-viewer-link.zip'
New-Archive (Join-Path $build 'mx-git-viewer-link') $archive 'mx-git-viewer-link/'
Write-Output $archive
