# Builds Warren's MSIX package: the tray app and the Command Palette
# extension in one package.
#
#   .\packaging\build.ps1 -Install
#       Registers the package for the current user from its folder, to try
#       it. Needs Developer Mode, because the package is not signed.
#
#   .\packaging\build.ps1 -Version 1.2.3.0
#       Makes target\msix\Warren.msix to upload to the Microsoft Store,
#       which signs it. Needs makeappx.exe from the Windows SDK. -Name,
#       -Publisher and -PublisherDisplayName override the manifest's
#       identity, e.g. for a fork with its own Store listing.
#Requires -Version 7
param(
    [string]$Name,
    [string]$Publisher,
    [string]$PublisherDisplayName,
    [string]$Version,
    [switch]$Install
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$root = Split-Path $PSScriptRoot
$stage = Join-Path $root 'target\msix\package'
$palette = Join-Path $root 'crates\warren-command-palette'

cargo build --release --package warren-app --package warren-command-palette --manifest-path (Join-Path $root 'Cargo.toml')

# Windows runs an installed package from its folder: remove it before
# replacing the files. The extension used to be a package of its own.
$manifest = [xml](Get-Content (Join-Path $PSScriptRoot 'AppxManifest.xml') -Raw)
if ($Install) {
    foreach ($old in @($manifest.Package.Identity.Name, 'KnausDev.Warren.CommandPalette')) {
        Get-AppxPackage $old | Remove-AppxPackage
    }
    Get-Process warren-app, warren-command-palette -ErrorAction Ignore |
        Where-Object Path -Like "$stage\*" |
        Stop-Process -Force
}

Remove-Item $stage -Recurse -Force -ErrorAction Ignore
New-Item (Join-Path $stage 'Public') -ItemType Directory -Force | Out-Null
foreach ($exe in 'warren-app', 'warren-command-palette') {
    Copy-Item (Join-Path $root "target\release\$exe.exe") $stage
}
Copy-Item (Join-Path $PSScriptRoot 'Assets') $stage -Recurse
# Windows needs it to pass the extension's objects to Command Palette.
Copy-Item (Join-Path $palette 'metadata\*.winmd') $stage

if ($Name) { $manifest.Package.Identity.Name = $Name }
if ($Publisher) { $manifest.Package.Identity.Publisher = $Publisher }
if ($PublisherDisplayName) { $manifest.Package.Properties.PublisherDisplayName = $PublisherDisplayName }
if ($Version) { $manifest.Package.Identity.Version = $Version }
$manifest.Save((Join-Path $stage 'AppxManifest.xml'))

if ($Install) {
    Add-AppxPackage -Register (Join-Path $stage 'AppxManifest.xml')
    Write-Host 'Installed. Start "Warren Workspaces" from the Start menu.'
    return
}

$makeappx = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" -ErrorAction Ignore |
    Sort-Object FullName -Descending |
    Select-Object -First 1
if (-not $makeappx) {
    throw 'makeappx.exe not found. Install the Windows SDK, or use -Install to try the package.'
}
$msix = Join-Path $root 'target\msix\Warren.msix'
& $makeappx.FullName pack /o /d $stage /p $msix
Write-Host "Made $msix"
