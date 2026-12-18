# Builds the Command Palette extension and registers it for the current user.
# Needs Developer Mode, because the package is not signed.
#Requires -Version 7
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$name = 'KnausDev.Warren.CommandPalette'
$exe = 'warren-command-palette'
$root = Split-Path (Split-Path $PSScriptRoot)
$package = Join-Path $root 'target\command-palette'

cargo build --release --package $exe --manifest-path (Join-Path $root 'Cargo.toml')

# Windows runs the extension from this folder. Removing the package ends it,
# and only then can its files be replaced.
Get-AppxPackage $name | Remove-AppxPackage
Get-Process $exe -ErrorAction Ignore |
    Where-Object Path -Like "$package\*" |
    Wait-Process -Timeout 10

New-Item (Join-Path $package 'Public') -ItemType Directory -Force | Out-Null
Copy-Item (Join-Path $root "target\release\$exe.exe") $package -Force
Copy-Item (Join-Path $PSScriptRoot 'package\*') $package -Recurse -Force
# Windows needs it to pass our objects to Command Palette.
Copy-Item (Join-Path $PSScriptRoot 'metadata\*.winmd') $package -Force

Add-AppxPackage -Register (Join-Path $package 'AppxManifest.xml')
# What it already shows still points to the program that has just ended.
Write-Host 'Installed. If Command Palette was open, run "Reload Command Palette extensions" in it.'
