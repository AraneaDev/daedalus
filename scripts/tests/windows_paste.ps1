# PasteAfterModeChange. Run with pwsh -File scripts/tests/windows_paste.ps1.
param([switch] $Receiver)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'This probe requires Windows ConPTY.' }
if (!$Receiver) {
    Push-Location "$PSScriptRoot/../.."
    try {
        cargo test --locked -p daedalusd --test daemon_integration paste_after_mode_change -- --nocapture
        if ($LASTEXITCODE) { throw 'PasteAfterModeChange failed' }
    } finally { Pop-Location }
    return
}

# The daemon launches this branch inside a fresh pane. Read UTF-16 directly
# from the console, without line editing, echo or a code page conversion.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class PasteReceiver {
    [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int id);
    [DllImport("kernel32.dll")] static extern bool SetConsoleMode(IntPtr handle, uint mode);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    static extern bool ReadConsoleW(IntPtr handle, [Out] char[] buffer, uint size,
                                    out uint count, IntPtr control);
    static readonly IntPtr input = GetStdHandle(-10);
    public static void Start() {
        // ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING
        if (!SetConsoleMode(input, 0x200) || !SetConsoleMode(GetStdHandle(-11), 5))
            throw new Exception("Cannot enable raw console I/O");
    }
    public static string ReadStage() {
        var data = new StringBuilder();
        var buffer = new char[256];
        while (data.Length < 4096) {
            uint count;
            if (!ReadConsoleW(input, buffer, (uint)buffer.Length, out count, IntPtr.Zero) || count == 0)
                throw new Exception("Console read failed");
            data.Append(buffer, 0, (int)count);
            if (data[data.Length - 1] == '|') return data.ToString(0, data.Length - 1);
        }
        throw new Exception("Unexpected console input");
    }
}
'@
[PasteReceiver]::Start()
[IO.File]::WriteAllText('platform', "Windows $([Environment]::OSVersion.Version) conhost $((Get-Item $env:SystemRoot/System32/conhost.exe).VersionInfo.FileVersion) pwsh $($PSVersionTable.PSVersion)")
function Read-Stage($stage, $sequence) {
    [Console]::Write("${sequence}${stage}-ready`r`n")
    [IO.File]::WriteAllText($stage, [PasteReceiver]::ReadStage())
}
Read-Stage before "`e[?2004h`e[?9001`$p"
# Query while enabled, then return to ordinary text before publishing the
# ready marker. Otherwise the delimiter itself can arrive as a Win32 key event.
Read-Stage during "`e[?9001h`e[?9001`$p`e[?9001l"
Read-Stage after  "`e[?9001`$p"
Read-Stage paste ''
Read-Stage enter ''
[Console]::Write("done-ready`r`n")
