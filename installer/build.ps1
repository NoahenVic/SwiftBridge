# Package the same two programs as the release zip. Only the build needs
# Inno Setup. The finished installer works without a network connection.
param(
    [ValidateSet('release', 'debug')]
    [string]$Profile = 'release',
    [switch]$Test,
    [ValidatePattern('^\d+\.\d+\.\d+\z')]
    [string]$UpgradeFrom,
    [string]$SigningThumbprint = $env:SWIFTBRIDGE_SIGNING_THUMBPRINT
)

$ErrorActionPreference = 'Stop'
if ($UpgradeFrom -and -not $Test) { throw 'Use -UpgradeFrom with -Test.' }
$Root = Split-Path -Parent $PSScriptRoot
$Tools = Join-Path $Root 'target\installer'
$Inno = Join-Path $Tools 'inno-7.1.1'
$Compiler = Join-Path $Inno 'ISCC.exe'

# A configured signer is mandatory. Never fall back to an unsigned build
# when the certificate, private key or Windows SDK is missing.
$Signing = @()
if ($SigningThumbprint) {
    if ($SigningThumbprint -notmatch '^[0-9a-fA-F]{40}\z') {
        throw 'Use the 40 hexadecimal digits of a Windows code signing certificate thumbprint.'
    }
    $Certificate = Get-ChildItem -LiteralPath 'Cert:\CurrentUser\My' -CodeSigningCert |
        Where-Object { $_.Thumbprint -eq $SigningThumbprint -and $_.HasPrivateKey -and
                      $_.NotBefore -le [datetime]::Now -and $_.NotAfter -gt [datetime]::Now }
    if (-not $Certificate) {
        throw 'The requested code signing certificate and private key must be available in CurrentUser\My.'
    }
    $Kits = Get-ItemPropertyValue -LiteralPath 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows Kits\Installed Roots',
        'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' -Name KitsRoot10 -ErrorAction SilentlyContinue
    $Tool = $Kits | ForEach-Object {
        Get-ChildItem -Path (Join-Path $_ 'bin\*\x64\signtool.exe') -ErrorAction SilentlyContinue
    } |
        Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
    if (-not $Tool) { throw 'Install the Windows SDK signing tools before signing Setup.' }
    $Sign = '$q' + $Tool.FullName + '$q sign /fd SHA256 /sha1 ' + $SigningThumbprint +
            ' /tr http://timestamp.digicert.com /td SHA256 $f'
    $Signing = @('--define=SignSetup', "--signtool=swiftbridge=$Sign")
}

# Use a private, portable compiler, including on GitHub's Windows runners.
# Check the pinned download before running it, even when it came from cache.
if (-not (Test-Path -LiteralPath $Compiler -PathType Leaf)) {
    New-Item -ItemType Directory -Force -Path $Tools | Out-Null
    $Package = Join-Path $Tools 'innosetup-7.1.1-x64.exe'
    $Url = 'https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe'
    $Digest = '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0'
    if (-not (Test-Path -LiteralPath $Package -PathType Leaf)) {
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Package
    }
    if ((Get-FileHash -LiteralPath $Package -Algorithm SHA256).Hash -ne $Digest) {
        throw "The Inno Setup download failed its SHA-256 check. Remove $Package and try again."
    }
    $Options = @('/PORTABLE=1', '/CURRENTUSER', '/VERYSILENT', '/SUPPRESSMSGBOXES',
                 '/NORESTART', '/NOICONS', ('/DIR="' + $Inno + '"'))
    $Process = Start-Process -FilePath $Package -ArgumentList $Options -WindowStyle Hidden -Wait -PassThru
    if ($Process.ExitCode -ne 0) { throw "Could not unpack Inno Setup (exit $($Process.ExitCode))." }
}

$Bin = Join-Path $Root "target\$Profile"
$Manifest = Get-Content -LiteralPath (Join-Path $Root 'Cargo.toml') -Raw
if ($Manifest -notmatch '(?m)^version\s*=\s*"((\d+\.\d+\.\d+)[-+a-zA-Z0-9.]*)"') {
    throw 'Could not read the SwiftBridge version from Cargo.toml.'
}
$Version = $Matches[1]
$Number = $Matches[2]
foreach ($Name in 'swiftbridge.exe', 'sb.exe') {
    $Said = & (Join-Path $Bin $Name) --version
    if ($LASTEXITCODE -ne 0 -or $Said -ne "swiftbridge $Version") {
        throw "Build both programs for $Version before packaging them."
    }
}

$Script = Join-Path $PSScriptRoot 'SwiftBridge.iss'
$Options = @('--quiet', '--no-ide-signtools', "--define=Profile=$Profile", "--define=Version=$Version", "--define=Number=$Number")
& $Compiler @Options @Signing "--output-dir=$Bin" $Script
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup could not build SwiftBridge-Setup.exe.' }
if ($SigningThumbprint) {
    $Signature = Get-AuthenticodeSignature -FilePath (Join-Path $Bin 'SwiftBridge-Setup.exe')
    if ($Signature.Status -ne 'Valid' -or $Signature.SignerCertificate.Thumbprint -ne $SigningThumbprint -or
        -not $Signature.TimeStamperCertificate) {
        throw 'Setup did not pass signature and timestamp verification. Do not distribute this file.'
    }
} else {
    Write-Host 'No Windows signing certificate selected. Setup is unsigned.'
}
Write-Host "Built $Bin\SwiftBridge-Setup.exe"

if ($Test) {
    & (Join-Path $PSScriptRoot 'test.ps1') -Compiler $Compiler -Options $Options -Bin $Bin -Version $Version -UpgradeFrom $UpgradeFrom
}
