# Called by build.ps1 -Test. Compile with a unique app ID and a stand-in
# for HKCU\Environment. Never run the public installer on the build PC.
param(
    [Parameter(Mandatory)][string]$Compiler,
    [Parameter(Mandatory)][string[]]$Options,
    [Parameter(Mandatory)][string]$Bin,
    [Parameter(Mandatory)][string]$Version,
    [string]$UpgradeFrom
)
$ErrorActionPreference = 'Stop'
$Id = 'SwiftBridge-Test-' + [Guid]::NewGuid().ToString('N')
# Setup expands short names such as RUNNER~1 in the path to its own EXE.
$TempRoot = [IO.Path]::GetFullPath($env:TEMP)
$Work = Join-Path $TempRoot $Id
$App = Join-Path $Work 'Installed app'
$Setup = Join-Path $Work 'SwiftBridge-Setup.exe'
$Uninstall = Join-Path $App 'unins000.exe'
$Key = "Software\$Id"
$User = [Microsoft.Win32.Registry]::CurrentUser
$Raw = [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames

function Invoke-Setup([string]$Program, [string[]]$Extra = @()) {
    $Log = Join-Path $Work 'setup.log'
    $Flags = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', ('/LOG="' + $Log + '"'))
    $Run = Start-Process -FilePath $Program -ArgumentList ($Flags + $Extra) -WindowStyle Hidden -Wait -PassThru
    if ($Run.ExitCode -ne 0) {
        Get-Content -LiteralPath $Log -Tail 30
        throw "$Program failed with exit code $($Run.ExitCode)."
    }
}

function Assert-PathValue($Expected, $Kind = 'ExpandString') {
    $Actual = $EnvKey.GetValue('Path', $null, $Raw)
    if ($Actual -cne $Expected) { throw "Expected PATH '$Expected', got '$Actual'." }
    if ($null -ne $Expected -and $EnvKey.GetValueKind('Path') -ne $Kind) {
        throw 'Setup changed the type of the PATH value.'
    }
}

New-Item -ItemType Directory -Path $Work | Out-Null
$EnvKey = $User.CreateSubKey("$Key\Environment")
try {
    $Original = '%SystemRoot%\System32;C:\Tools With Spaces;C:\SwiftBridge-Other'
    $EnvKey.SetValue('Path', $Original, 'ExpandString')
    if ($UpgradeFrom) {
        # Use the previous release binaries with the same isolated AppId,
        # shortcut, install folder and PATH as the upgrade under test.
        if ($UpgradeFrom -notmatch '^\d+\.\d+\.\d+\z' -or
            [version]$UpgradeFrom -ge [version]($Version.Split('-')[0])) {
            throw 'Choose an earlier release for the installer upgrade test.'
        }
        $Previous = Join-Path (Split-Path -Parent $Bin) "v$UpgradeFrom"
        foreach ($Name in 'sb', 'swiftbridge') {
            if (-not (Test-Path -LiteralPath "$Previous\$Name.exe" -PathType Leaf)) {
                throw "Extract the verified v$UpgradeFrom Windows zip to $Previous first."
            }
        }
        & $Compiler --quiet --no-ide-signtools "--define=Profile=v$UpgradeFrom" `
            "--define=Version=$UpgradeFrom" "--define=Number=$UpgradeFrom" `
            "--define=TestId=$Id" "--output-dir=$Work" (Join-Path $PSScriptRoot 'SwiftBridge.iss')
        if ($LASTEXITCODE -ne 0) { throw 'Could not compile the earlier test installer.' }
        Invoke-Setup $Setup
        Assert-PathValue "$Original;$App"
        foreach ($Name in 'sb', 'swiftbridge') {
            $Said = & "$App\$Name.exe" --version
            if ($LASTEXITCODE -ne 0 -or $Said -ne "swiftbridge $UpgradeFrom") {
                throw "Unexpected starting version for $Name."
            }
        }
    }

    & $Compiler @Options "--define=TestId=$Id" "--output-dir=$Work" (Join-Path $PSScriptRoot 'SwiftBridge.iss')
    if ($LASTEXITCODE -ne 0) { throw 'Could not compile the test installer.' }

    Invoke-Setup $Setup
    Assert-PathValue "$Original;$App"
    if (Test-Path -LiteralPath "$App\swiftbridge-sideload.exe") { throw 'Setup installed the optional helper.' }
    if (-not (Test-Path -LiteralPath "$App\SwiftBridge.lnk")) { throw 'Missing shortcut.' }

    # Look up both commands from a different folder without relying on a
    # SwiftBridge already installed on the developer's machine.
    $OldPath = $env:Path
    try {
        $env:Path = $EnvKey.GetValue('Path')
        foreach ($Name in 'sb', 'swiftbridge') {
            $Found = (Get-Command $Name -CommandType Application | Select-Object -First 1).Source
            if ($Found -ne "$App\$Name.exe") { throw "Unexpected command location: $Found" }
            if ((Get-FileHash -LiteralPath $Found).Hash -ne (Get-FileHash -LiteralPath "$Bin\$Name.exe").Hash) {
                throw "Setup installed the wrong $Name.exe."
            }
            $Said = & $env:ComSpec /d /c "$Name --version"
            if ($LASTEXITCODE -ne 0 -or $Said -ne "swiftbridge $Version") { throw "$Name failed: $Said" }
        }
    }
    finally { $env:Path = $OldPath }
    if ($UpgradeFrom) { Write-Host "Both commands upgraded from $UpgradeFrom to $Version." }

    Invoke-Setup $Setup
    Assert-PathValue "$Original;$App"
    $EnvKey.SetValue('Path', "$Original;$App;C:\Later", 'ExpandString')
    Set-Content -LiteralPath "$App\keep.txt" -Value 'Unrelated file'
    Invoke-Setup $Uninstall
    Assert-PathValue "$Original;C:\Later"
    foreach ($Name in 'sb.exe', 'swiftbridge.exe', 'SwiftBridge.lnk') {
        if (Test-Path -LiteralPath "$App\$Name") { throw "Uninstall left $Name behind." }
    }
    if (-not (Test-Path -LiteralPath "$App\keep.txt")) { throw 'Uninstall removed an unrelated file.' }

    $Existing = $Original + ';"%TEMP%\' + $Id + '\INSTALLED APP\"'
    $EnvKey.SetValue('Path', $Existing, 'ExpandString')
    Invoke-Setup $Setup
    Assert-PathValue $Existing
    Invoke-Setup $Uninstall
    Assert-PathValue $Existing

    $EnvKey.SetValue('Path', $Original, 'String')
    Invoke-Setup $Setup @('/TASKS="!addtopath"')
    Assert-PathValue $Original 'String'
    Invoke-Setup $Uninstall
    Assert-PathValue $Original 'String'

    $LongPath = ('C:\Another directory;' * 80) + 'C:\Last;'
    $EnvKey.SetValue('Path', $LongPath, 'String')
    Invoke-Setup $Setup
    Assert-PathValue "$LongPath$App;" 'String'
    Invoke-Setup $Uninstall
    Assert-PathValue $LongPath 'String'

    # The same text in REG_SZ stays literal. Only an expandable value
    # can use %TEMP% in place of the real directory.
    $EnvKey.SetValue('Path', $Existing, 'String')
    Invoke-Setup $Setup
    Assert-PathValue "$Existing;$App" 'String'
    Invoke-Setup $Uninstall
    Assert-PathValue $Existing 'String'

    foreach ($Kind in 'String', 'ExpandString') {
        $EnvKey.SetValue('Path', '', $Kind)
        Invoke-Setup $Setup
        Assert-PathValue $App $Kind
        Invoke-Setup $Uninstall
        Assert-PathValue '' $Kind
    }

    $Prior = Join-Path $Work 'Previous tools'
    New-Item -ItemType Directory -Path $Prior | Out-Null
    Copy-Item -LiteralPath "$Bin\sb.exe" -Destination $Prior
    $OldCommands = "$Original;$Prior"
    $EnvKey.SetValue('Path', $OldCommands, 'ExpandString')
    Invoke-Setup $Setup
    Assert-PathValue "$App;$OldCommands"
    try {
        $env:Path = $EnvKey.GetValue('Path')
        foreach ($Name in 'sb', 'swiftbridge') {
            $Found = (Get-Command $Name -CommandType Application | Select-Object -First 1).Source
            if ($Found -ne "$App\$Name.exe") { throw "Conflicting command took priority at $Found" }
        }
    }
    finally { $env:Path = $OldPath }
    Invoke-Setup $Uninstall
    Assert-PathValue $OldCommands
    if (-not (Test-Path -LiteralPath "$Prior\sb.exe")) { throw 'Removed an earlier command.' }

    # A machine command takes precedence over every user entry. Check
    # the warning using an isolated registry key in HKCU.
    $Machine = $User.CreateSubKey("$Key\Machine")
    try {
        $Machine.SetValue('Path', $Prior, 'String')
        $EnvKey.SetValue('Path', $Original, 'ExpandString')
        Invoke-Setup $Setup
        if (-not (Select-String -Quiet -SimpleMatch -LiteralPath "$Work\setup.log" -Pattern "Earlier PATH command takes priority: $Prior\sb.exe")) {
            throw 'Missing machine PATH conflict warning.'
        }
        if ($Machine.GetValue('Path') -ne $Prior) { throw 'Changed the machine PATH.' }
        Invoke-Setup $Uninstall
        Assert-PathValue $Original
        $Machine.DeleteValue('Path')
    }
    finally { $Machine.Dispose() }

    $EnvKey.DeleteValue('Path')
    Invoke-Setup $Setup
    Assert-PathValue $App
    Invoke-Setup $Uninstall
    Assert-PathValue $null
    Write-Host 'Installer checks passed.'
}
finally {
    $EnvKey.Dispose()
    $User.DeleteSubKeyTree($Key, $false)
    if ((Resolve-Path -LiteralPath $Work).Path -eq (Join-Path $TempRoot $Id)) {
        Remove-Item -LiteralPath $Work -Recurse -Force
    }
}
