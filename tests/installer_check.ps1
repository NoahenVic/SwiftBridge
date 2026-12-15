# Local fixtures only. No PATH, registry or release changes.
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).ProviderPath
$Base = Join-Path ([IO.Path]::GetTempPath()) ('sb-install-check-' + [guid]::NewGuid().ToString('N'))
$Source = Join-Path $Base 'dist'
$Installer = Join-Path $Root 'install.ps1'
New-Item -ItemType Directory -Path $Source | Out-Null
try {
    $Fixture = Join-Path $Base 'fixture.exe'
    'fn main() {
        let path = std::env::current_exe().unwrap();
        let short = path.file_name().unwrap() == "sb.exe";
        let parent = path.parent().unwrap();
        if !parent.join("swiftbridge.updating").exists() { std::process::exit(5); }
        if parent.join("fail").exists() && short { std::process::exit(19); }
        if parent.join("wrong").exists() && short { println!("swiftbridge 0.1.0"); return; }
        println!("swiftbridge 0.8.0");
    }' | rustc -o $Fixture -
    if ($LASTEXITCODE) { throw 'Fixture did not compile.' }
    $Hash = (Get-FileHash -LiteralPath $Fixture).Hash
    foreach ($Name in 'swiftbridge-windows-x64.exe', 'sb-windows-x64.exe') {
        Copy-Item -LiteralPath $Fixture -Destination (Join-Path $Source $Name)
        Add-Content -LiteralPath (Join-Path $Source 'SHA256SUMS') -Value "$Hash  $Name" -Encoding ASCII
    }
    foreach ($Case in 'new', 'fail', 'wrong', 'upgrade') {
        $To = Join-Path $Base $Case
        New-Item -ItemType Directory -Path $To | Out-Null
        $Marker = if ($Case -eq 'wrong') { 'wrong' } elseif ($Case -ne 'upgrade') { 'fail' }
        if ($Marker) { New-Item -ItemType File -Path (Join-Path $To $Marker) | Out-Null }
        if ($Case -ne 'new') {
            foreach ($Name in 'swiftbridge.exe', 'sb.exe') {
                Set-Content -LiteralPath (Join-Path $To $Name) -Value "old $Name"
            }
        }
        $Failed = $false
        try { & $Installer -From $Source -To $To -NoPath }
        catch {
            if ($_.Exception.Message -notlike '*previous files were restored*') { throw }
            $Failed = $true
        }
        if ($Failed -ne ($Case -ne 'upgrade')) { throw "Incorrect result for $Case." }
        foreach ($Name in 'swiftbridge.exe', 'sb.exe') {
            $File = Join-Path $To $Name
            if ($Case -eq 'new') {
                if (Test-Path -LiteralPath $File) { throw 'Left a partial installation.' }
            } elseif ($Failed) {
                if ((Get-Content -LiteralPath $File) -ne "old $Name") { throw "Did not restore $Name." }
            } elseif ((Get-FileHash -LiteralPath $File).Hash -ne $Hash) { throw "Did not replace $Name." }
        }
        if (Get-ChildItem -LiteralPath $To -Filter '*.old-*') { throw 'Stale backup.' }
        if (Test-Path -LiteralPath (Join-Path $To 'swiftbridge.updating')) { throw 'Stale update lock.' }
    }
    Write-Output 'Local installation, rollback, version mismatch and clean update passed.'
} finally {
    if ((Resolve-Path -LiteralPath $Base).ProviderPath -eq [IO.Path]::GetFullPath($Base)) {
        Remove-Item -LiteralPath $Base -Recurse -Force
    }
}
