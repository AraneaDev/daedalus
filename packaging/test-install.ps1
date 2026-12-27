# Offline. Only -CiNative invokes the real system installer on a CI runner.
param([switch]$CiNative)
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
$original = $env:LOCALAPPDATA
$installer = Join-Path $PSScriptRoot 'install.ps1'
$release = '1.2.3'
$fixture = $root
$mode = 'ok'
$calls = @{ msi = $false }

function Invoke-RestMethod($Uri) {
    if ($Uri -ne 'https://api.github.com/repos/AraneaDev/daedalus/releases/latest') { throw 'Unexpected release source' }
    @{ tag_name = "v$release" }
}
function Invoke-WebRequest($Uri, $OutFile, [switch]$UseBasicParsing) {
    $name = Split-Path -Leaf $OutFile
    if ($Uri -cne "https://github.com/AraneaDev/daedalus/releases/download/v$release/$name") {
        throw 'Unexpected download URL'
    }
    Copy-Item -LiteralPath (Join-Path $fixture $name) -Destination $OutFile
    if ($name.EndsWith('.sha256')) {
        if ($mode -eq 'wrong') { [IO.File]::AppendAllText($OutFile, 'extra') }
    } elseif ($mode -eq 'corrupt') {
        [IO.File]::WriteAllText($OutFile, 'bad')
    } elseif ($mode -eq 'partial') {
        throw 'Interrupted download'
    }
}
function Start-Process($FilePath, $ArgumentList, [switch]$Wait, [switch]$PassThru) {
    $calls.msi = $true
    if ($FilePath -ne 'msiexec' -or !$ArgumentList.Contains('daedalus-1.2.3-x64.msi')) {
        throw 'Unexpected installer'
    }
    @{ ExitCode = 0 }
}
function Assert-Rejected([switch]$Portable, $Expected = 'SHA-256 verification failed|Interrupted download') {
    try { & $installer -Portable:$Portable }
    catch {
        if ($_.Exception.Message -match $Expected) { return }
        throw
    }
    throw 'Expected failure'
}

try {
    $env:LOCALAPPDATA = Join-Path $root 'test profile'
    $dir = Join-Path $env:LOCALAPPDATA 'Daedalus\portable'
    $exe = Join-Path $dir 'daedalus-ui.exe'
    $marker = Join-Path $dir 'managed-v1'
    [IO.Directory]::CreateDirectory($env:LOCALAPPDATA) | Out-Null
    $client = "daedalus-ui-$release-windows-x86_64.exe"
    foreach ($asset in $client, "daedalus-$release-x64.msi") {
        $path = Join-Path $root $asset
        [IO.File]::WriteAllText($path, $asset)
        $hash = (Get-FileHash -LiteralPath $path).Hash.ToLowerInvariant()
        [IO.File]::WriteAllText("$path.sha256", "$hash  $asset`n")
    }
    foreach ($mode in 'wrong','corrupt','partial') {
        Assert-Rejected
        Assert-Rejected -Portable
        if ($calls.msi -or (Test-Path -LiteralPath $dir)) { throw 'Installed a broken download' }
    }
    $mode = 'ok'
    & $installer
    if (!$calls.msi) { throw 'Missing MSI invocation' }
    & $installer -Portable
    if ([IO.File]::ReadAllText($marker) -cne "daedalus-ui-v1`n") { throw 'Bad marker' }
    [IO.File]::WriteAllText($exe, 'old')
    $mode = 'corrupt'
    Assert-Rejected -Portable
    if ([IO.File]::ReadAllText($exe) -cne 'old') { throw 'Damaged existing client' }
    $mode = 'ok'
    & $installer -Portable
    if ([IO.File]::ReadAllText($exe) -cne $client) { throw 'Wrong portable client' }
    [IO.File]::WriteAllText($marker, 'other')
    Assert-Rejected -Portable -Expected 'unmanaged'
    if ($CiNative -and $env:GITHUB_ACTIONS -eq 'true') {
        Remove-Item -LiteralPath $exe, $marker
        $fixture = (Resolve-Path dist).Path
        $release = $env:VERSION
        & $installer -Portable
        $built = Join-Path $fixture "daedalus-ui-$release-windows-x86_64.exe"
        if ((Get-FileHash $exe).Hash -ne (Get-FileHash $built).Hash) { throw 'Wrong portable asset' }
    }
} finally {
    $env:LOCALAPPDATA = $original
    Remove-Item -LiteralPath $root -Recurse -Force
}

if ($CiNative -and $env:GITHUB_ACTIONS -eq 'true') {
    Remove-Item Function:Start-Process
    & $installer -Quiet
    $daemon = Join-Path $env:ProgramFiles 'Daedalus\daedalusd.exe'
    $expected = (Get-FileHash 'target/release/daedalusd.exe').Hash
    if ((Get-FileHash $daemon).Hash -ne $expected) { throw 'Wrong installed daemon' }
    if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Repair test requires a hosted runner' }
    Move-Item -LiteralPath $daemon -Destination (Join-Path $env:RUNNER_TEMP 'daemon.before-repair')
    if (Test-Path -LiteralPath $daemon) { throw 'Expected a missing daemon before repair' }
    $msi = (Resolve-Path "dist/daedalus-$env:VERSION-x64.msi").Path
    # The installer removed its temporary download. Re-cache from the original build artifact.
    $log = Join-Path $env:RUNNER_TEMP 'daedalus-msi-repair.log'
    $arguments = "/i `"$msi`" REINSTALL=ALL REINSTALLMODE=vomus /qn /norestart /L*v `"$log`""
    $repair = Start-Process msiexec -ArgumentList $arguments -Wait -PassThru
    if ($repair.ExitCode -ne 0) {
        if (Test-Path -LiteralPath $log) {
            Select-String -Path $log -Pattern 'Return value 3' -Context 12,0 | Select-Object -First 3
            Get-Content -LiteralPath $log -Tail 30
        }
        throw "MSI repair failed with $($repair.ExitCode)"
    }
    if ((Get-FileHash $daemon).Hash -ne $expected) { throw 'Wrong repaired daemon' }
}
