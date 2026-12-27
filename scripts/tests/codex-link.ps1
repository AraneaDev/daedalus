# Exercise the attended PowerShell session with an offline protocol fixture.
param([switch]$Serve)
$ErrorActionPreference = 'Stop'
$root = [IO.Directory]::CreateTempSubdirectory('daedalus-link-').FullName
if (!$Serve) { $env:DAEDALUS_HOST_PID = "$PID" }
$env:DAEDALUS_PANE_ID = 'fixture'
$env:DAEDALUS_LINK_TEST = $root
$env:DAEDALUS_PS_TEST = (Resolve-Path "$PSScriptRoot/../../crates/daedalusd/src/shell_integration/daedalus.ps1").Path
$pipe = $null
$child = $null
try {
    @'
using System;
public class Fixture {
    static void Send(string value) { Console.WriteLine(value.Replace('~', '"')); }
    public static void Main(string[] args) {
        if (args.Length != 1 || args[0] != "app-server") return;
        if (!Console.ReadLine().Contains("initialize")) return;
        Send("{~id~:1,~result~:{~userAgent~:~test~}}");
        if (!Console.ReadLine().Contains("initialized")) return;
        var start = Console.ReadLine();
        if (!start.Contains("thread/start") || !start.Contains("read-only")) return;
        Send("{~id~:2,~result~:{~thread~:{~id~:~private~}}}");
        var request = Console.ReadLine();
        if (!request.Contains("turn/start") || !request.Contains("private") || !request.Contains("literal")) return;
        Send("{~id~:3,~result~:{~turn~:{~id~:~mine~}}}");
        Send("{~method~:~turn/completed~,~params~:{~threadId~:~other~,~turn~:{~id~:~mine~,~status~:~failed~}}}");
        Send("{~method~:~item/completed~,~params~:{~threadId~:~private~,~turnId~:~mine~,~item~:{~type~:~agentMessage~,~text~:~answer~}}}");
        Send("{~method~:~turn/completed~,~params~:{~threadId~:~private~,~turn~:{~id~:~mine~,~status~:~completed~}}}");
        if (Environment.GetEnvironmentVariable("DAEDALUS_TEST_EXIT") != "yes") Console.ReadLine();
    }
}
'@ | Set-Content "$root\fixture.cs"
    & "$env:WINDIR/Microsoft.NET/Framework64/v4.0.30319/csc.exe" /nologo "/out:$root\codex.exe" "$root\fixture.cs"
    if ($LASTEXITCODE) { throw 'Fixture compile failed' }
    if ($Serve) {
        $global:__daedalus_ps_initialized = $true
        . $env:DAEDALUS_PS_TEST
        Push-Location $root
        try { Connect-DaedalusCodex -Executable "$root\codex.exe" } finally { Pop-Location }
        return
    }
    $script = @'
$ErrorActionPreference = 'Stop'
Set-Location $env:DAEDALUS_LINK_TEST
$global:__daedalus_ps_initialized = $true
. $env:DAEDALUS_PS_TEST
Connect-DaedalusCodex -Executable "$env:DAEDALUS_LINK_TEST\codex.exe"
'@
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($script))
    $child = Start-Process "$PSHOME/pwsh.exe" -ArgumentList "-NoProfile -NonInteractive -EncodedCommand $encoded" -WorkingDirectory $root -NoNewWindow -PassThru -RedirectStandardOutput "$root\out" -RedirectStandardError "$root\err"
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', "daedalus-codex-$PID-$($child.Id)", 'InOut', 'Asynchronous')
    $pipe.Connect(15000)
    function Exchange($line, $expected) {
        if ($line) {
            $bytes = [Text.Encoding]::UTF8.GetBytes("$line`n")
            $pipe.Write($bytes,0,$bytes.Length)
        }
        $data = [byte[]]::new(1)
        $read = $pipe.ReadAsync($data,0,1)
        if (!$read.Wait(10000) -or $read.Result -ne 1 -or [char]$data[0] -cne $expected) { throw "Expected $expected" }
    }
    Exchange 'codex-v1' 'R'
    Exchange '"literal $(exit 1)"' 'A'
    Exchange '' 'C'
    $pipe.Dispose()
    if (!$child.WaitForExit(5000) -or $child.ExitCode -or !(Select-String -Quiet 'answer' "$root\out")) { throw 'Missing response or failed shutdown' }
    'Codex link fixture passed'
} finally {
    if ($pipe) { $pipe.Dispose() }
    if ($child -and !$child.HasExited) { $child.Kill($true); $child.WaitForExit() }
    if ($child -and $child.ExitCode -and (Test-Path "$root\err")) { Get-Content "$root\err" | Select-Object -First 4 }
    Remove-Item -LiteralPath $root -Recurse -Force
}
