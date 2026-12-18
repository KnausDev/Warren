# Builds Warren's MSIX package: the tray app and the Command Palette
# extension in one package.
#
#   .\packaging\build.ps1 -Install
#       Registers the package for the current user from its folder, to try
#       it. Needs Developer Mode, because the package is not signed.
#
#   .\packaging\build.ps1
#       Makes target\msix\Warren_<version>_x64.msix to upload to the
#       Microsoft Store, which signs it. Needs the Windows SDK. The version
#       comes from Cargo.toml unless -Version gives one. -Name, -Publisher
#       and -PublisherDisplayName override the manifest's identity, e.g. for
#       a fork with its own Store listing.
#
#   .\packaging\build.ps1 -Sign
#       The same, signed with a test certificate for installing outside the
#       Store. The certificate is made once and kept in your certificate
#       store; target\msix\Warren-test.cer is what testers trust first.
param(
    [string]$Name,
    [string]$Publisher,
    [string]$PublisherDisplayName,
    [string]$Version,
    [switch]$Install,
    [switch]$Sign
)
$ErrorActionPreference = 'Stop'

# Windows PowerShell treats a program's progress on stderr as an error;
# only the exit code says whether it failed.
function Invoke-Native {
    $ErrorActionPreference = 'Continue'
    & $args[0] $args[1..($args.Count - 1)] 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE) { throw "$($args[0]) failed with exit code $LASTEXITCODE" }
}

$root = Split-Path $PSScriptRoot
$sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\makeappx.exe" -ErrorAction Ignore |
    Sort-Object FullName -Descending | Select-Object -First 1 | Split-Path
if (-not $sdk) { throw 'Install the Windows SDK, it has makeappx, makepri and signtool.' }
if (-not $Version) {
    # The Store wants four numbers, the last one 0.
    $line = Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"(.+)"' | Select-Object -First 1
    $Version = "$($line.Matches[0].Groups[1].Value).0"
}
# An installed package runs from its folder and keeps its files in use, so
# it gets a folder of its own.
$stage = Join-Path $root $(if ($Install) { 'target\msix\installed' } else { 'target\msix\layout' })
$palette = Join-Path $root 'crates\warren-command-palette'

Invoke-Native cargo build --release --package warren-app --package warren-command-palette --manifest-path (Join-Path $root 'Cargo.toml')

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
$manifest.Package.Identity.Version = $Version
$manifest.Save((Join-Path $stage 'AppxManifest.xml'))

# Lets Windows pick the picture of the right size.
$config = Join-Path $root 'target\msix\priconfig.xml'
Invoke-Native "$sdk\makepri.exe" createconfig /cf $config /dq en-US /pv 10.0.0 /o | Out-Null
Invoke-Native "$sdk\makepri.exe" new /pr $stage /cf $config /mn (Join-Path $stage 'AppxManifest.xml') /of (Join-Path $stage 'resources.pri') /o | Out-Null

if ($Install) {
    Add-AppxPackage -Register (Join-Path $stage 'AppxManifest.xml')
    Write-Host 'Installed. Start "Warren Workspaces" from the Start menu.'
    return
}

$msix = Join-Path $root "target\msix\Warren_${Version}_x64.msix"
Invoke-Native "$sdk\makeappx.exe" pack /o /d $stage /p $msix | Out-Null
if (-not $Sign) {
    Write-Host "Made $msix. Upload it in Partner Center, under Packages."
    return
}

# A package installs only if its signer is the publisher in the manifest.
$publisher = $manifest.Package.Identity.Publisher
$cert = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
    Where-Object { $_.Subject -eq $publisher -and $_.NotAfter -gt (Get-Date) } |
    Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type Custom -Subject $publisher `
        -KeyUsage DigitalSignature -FriendlyName 'Warren Workspaces test signing' `
        -CertStoreLocation Cert:\CurrentUser\My `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
}
Invoke-Native "$sdk\signtool.exe" sign /fd SHA256 /sha1 $cert.Thumbprint $msix | Out-Null
$cer = Join-Path $root 'target\msix\Warren-test.cer'
Export-Certificate -Cert $cert -FilePath $cer | Out-Null
Write-Host "Made $msix, signed for testing."
Write-Host "Testers first trust $cer (Local Machine > Trusted People), then open the .msix."
