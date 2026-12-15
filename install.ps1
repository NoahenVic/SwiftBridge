# Installs SwiftBridge for the current user, without needing Rust:
#
#   irm https://raw.githubusercontent.com/NoahenVic/SwiftBridge/main/install.ps1 | iex
#
# It downloads the newest published version, checks it against the release's
# SHA-256 list, puts swiftbridge.exe and sb.exe in a folder of your own and
# adds that folder to your PATH. Afterwards `swiftbridge update` keeps it
# current.
#
# Saved to a file, it takes options:
#
#   .\install.ps1 -Beta            also consider beta versions
#   .\install.ps1 -To D:\Tools     install somewhere else
#   .\install.ps1 -NoPath          leave PATH alone
#   .\install.ps1 -From .\dist     install from files you already downloaded

param(
    [string]$To = "",
    [string]$From = "",
    [switch]$Beta,
    [switch]$NoPath
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$Repo = "NoahenVic/SwiftBridge"
$Downloads = "https://github.com/$Repo/releases/download/"
# What a release calls each program, and what it is called once installed.
# The sideload helper is deliberately not among them: it is an optional part
# that `swiftbridge install` fetches for someone who asks for it.
$Programs = [ordered]@{
    "swiftbridge-windows-x64.exe" = "swiftbridge.exe"
    "sb-windows-x64.exe"          = "sb.exe"
}

function Stop-Install([string]$Message) {
    Write-Host ""
    Write-Host "  x $Message" -ForegroundColor Red
    Write-Host ""
    throw $Message
}

function Get-SwiftBridgeProgramVersion([string]$File) {
    $Lines = @(& $File --version)
    if ($LASTEXITCODE -ne 0 -or $Lines.Count -ne 1 -or
        $Lines[0] -cnotmatch '^swiftbridge ([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?)$') {
        throw "The version check failed for $File."
    }
    return $Matches[1]
}

if ($env:PROCESSOR_ARCHITECTURE -notin @("AMD64", "ARM64")) {
    Stop-Install "SwiftBridge is published for 64-bit Windows only."
}
if (-not $To) { $To = Join-Path $env:LOCALAPPDATA "Programs\SwiftBridge" }

Write-Host ""
Write-Host "  SwiftBridge" -ForegroundColor Cyan

# Everything is gathered in a folder of its own first. Nothing installed is
# touched until every file is there and matches its checksum.
$Staging = Join-Path ([IO.Path]::GetTempPath()) ("swiftbridge-install-" + [Guid]::NewGuid().ToString("N"))
$InstallLock = $null
New-Item -ItemType Directory -Path $Staging | Out-Null
try {
    if ($From) {
        $Version = "the files in $From"
        foreach ($Name in @($Programs.Keys) + "SHA256SUMS") {
            $Source = Join-Path $From $Name
            if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) { Stop-Install "$From has no $Name." }
            Copy-Item -LiteralPath $Source -Destination (Join-Path $Staging $Name)
        }
    }
    else {
        $Headers = @{ "User-Agent" = "swiftbridge-install"; "Accept" = "application/vnd.github+json" }
        try {
            if ($Beta) {
                $Releases = Invoke-RestMethod -UseBasicParsing -Headers $Headers -Uri "https://api.github.com/repos/$Repo/releases?per_page=30"
                # GitHub lists the newest first.
                $Release = @($Releases | Where-Object { -not $_.draft })[0]
            }
            else {
                $Release = Invoke-RestMethod -UseBasicParsing -Headers $Headers -Uri "https://api.github.com/repos/$Repo/releases/latest"
            }
        }
        catch {
            Stop-Install "No published version could be found on GitHub: $($_.Exception.Message)"
        }
        if (-not $Release) { Stop-Install "No version has been published yet." }
        $Version = $Release.tag_name
        Write-Host "  Downloading $Version"

        foreach ($Name in @($Programs.Keys) + "SHA256SUMS") {
            $Asset = $Release.assets | Where-Object { $_.name -eq $Name } | Select-Object -First 1
            if (-not $Asset) { Stop-Install "$Version has no $Name." }
            $Address = [string]$Asset.browser_download_url
            if (-not $Address.StartsWith($Downloads)) { Stop-Install "$Version points to a download outside its own repository." }
            Invoke-WebRequest -UseBasicParsing -Headers @{ "User-Agent" = "swiftbridge-install" } -Uri $Address -OutFile (Join-Path $Staging $Name)
        }
    }

    # The list has a checksum and a file name on each line.
    $Sums = @{}
    foreach ($Line in Get-Content -LiteralPath (Join-Path $Staging "SHA256SUMS")) {
        $Parts = $Line.Trim() -split "\s+", 2
        if ($Parts.Count -eq 2) { $Sums[$Parts[1].TrimStart("*")] = $Parts[0].ToLower() }
    }
    foreach ($Name in $Programs.Keys) {
        $Actual = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $Staging $Name)).Hash.ToLower()
        if (-not $Sums.ContainsKey($Name)) { Stop-Install "The release lists no checksum for $Name." }
        if ($Sums[$Name] -ne $Actual) { Stop-Install "$Name does not match its checksum, so nothing was installed." }
    }

    New-Item -ItemType Directory -Force -Path $To | Out-Null
    $To = (Resolve-Path -LiteralPath $To).ProviderPath
    # Startup recovery must leave our backups alone while both programs run.
    $LockPath = Join-Path $To 'swiftbridge.updating'
    $InstallLock = [IO.File]::Open($LockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::Write, [IO.FileShare]::None)
    $Stamp = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    $Replaced = @()
    try {
        foreach ($Name in $Programs.Keys) {
            $Target = Join-Path $To $Programs[$Name]
            $Aside = "$Target.old-$Stamp"
            if (Test-Path -LiteralPath $Target -PathType Container) { throw "Expected a file at $Target." }
            # A program that is running cannot be overwritten, but it can be
            # renamed. SwiftBridge clears the renamed one away at its next start.
            $HadFile = Test-Path -LiteralPath $Target -PathType Leaf
            if ($HadFile) { Move-Item -LiteralPath $Target -Destination $Aside }
            $Replaced += , @($Target, $Aside, $HadFile)
            Move-Item -LiteralPath (Join-Path $Staging $Name) -Destination $Target
        }
        $Installed = Get-SwiftBridgeProgramVersion (Join-Path $To 'swiftbridge.exe')
        $ShortVersion = Get-SwiftBridgeProgramVersion (Join-Path $To 'sb.exe')
        if ($Installed -cne $ShortVersion -or (-not $From -and "v$Installed" -cne $Version)) {
            throw "The installed versions do not match each other or the requested release."
        }
    }
    catch {
        $Failure = $_.Exception.Message
        $Unrestored = @()
        foreach ($Pair in $Replaced) {
            try {
                if (Test-Path -LiteralPath $Pair[0] -PathType Leaf) { Remove-Item -LiteralPath $Pair[0] -Force }
                if ($Pair[2]) { Move-Item -LiteralPath $Pair[1] -Destination $Pair[0] }
            }
            catch {
                $Unrestored += $_.Exception.Message
            }
        }
        if ($Unrestored.Count) { Stop-Install "Installation failed. $Failure Recovery was incomplete. $($Unrestored -join ' ')" }
        Stop-Install "Installation failed. $Failure The previous files were restored."
    }
    foreach ($Pair in $Replaced) {
        if ($Pair[2]) { Remove-Item -LiteralPath $Pair[1] -Force -ErrorAction SilentlyContinue }
    }
}
finally {
    if ($InstallLock) {
        $InstallLock.Dispose()
        Remove-Item -LiteralPath $LockPath -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -LiteralPath $Staging -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "  Installed swiftbridge $Installed in $To" -ForegroundColor Green

if (-not $NoPath) {
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $Folders = @($UserPath -split ";" | Where-Object { $_ })
    if ($Folders -notcontains $To) {
        [Environment]::SetEnvironmentVariable("Path", (($Folders + $To) -join ";"), "User")
        Write-Host "  Added that folder to your PATH. Open a new terminal to use it."
    }
    if (@($env:Path -split ";") -notcontains $To) { $env:Path = "$env:Path;$To" }
}

Write-Host ""
Write-Host "  Start with:  swiftbridge" -ForegroundColor Cyan
Write-Host "  Later on:    swiftbridge update"
Write-Host ""
