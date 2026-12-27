# Daedalus non-destructive PowerShell shell integration (OSC 7 + OSC 133)
if (-not $global:__daedalus_ps_initialized) {
    $global:__daedalus_ps_initialized = $true
    $global:__daedalus_ps_first_prompt = $true
    $global:__daedalus_ps_last_history_id = 0
    $global:__daedalus_ps_orig_prompt = $function:prompt

    function global:__daedalus_ps_encode_path {
        param([string]$providerPath)

        $normalized = $providerPath -replace '\\', '/'
        $prefix = if ($normalized.StartsWith('//')) { '//' } else { '/' }
        $segments = $normalized.TrimStart('/') -split '/' | ForEach-Object {
            if ($_ -match '^[A-Za-z]:$') { $_ } else { [System.Uri]::EscapeDataString($_) }
        }
        $prefix + ($segments -join '/')
    }

    function global:__daedalus_ps_native_history_command {
        param([string]$line)

        $tokens = $null
        $errors = $null
        $parsed = [System.Management.Automation.Language.Parser]::ParseInput($line, [ref]$tokens, [ref]$errors)
        $statements = $parsed.EndBlock.Statements
        if ($errors.Count -gt 0 -or $statements.Count -eq 0) { return }
        $pipeline = $statements[$statements.Count - 1]
        if ($pipeline -isnot [System.Management.Automation.Language.PipelineAst]) { return }
        $commands = $pipeline.PipelineElements
        $command = $commands[$commands.Count - 1]
        if ($command -isnot [System.Management.Automation.Language.CommandAst]) { return }

        $name = $command.GetCommandName()
        if (-not $name) { return }
        $matches = @(Microsoft.PowerShell.Core\Get-Command -Name $name -ListImported -ErrorAction Ignore)
        if ($matches.Count -eq 0) { return }
        $resolved = $matches[0]
        if ($resolved -is [System.Management.Automation.AliasInfo]) { $resolved = $resolved.ResolvedCommand }
        if ($null -eq $resolved) { return }
        if ($resolved.CommandType -ne 'Application') { return $false }

        # Argument evaluation or an earlier pipeline element can fail before
        # a native process actually runs. Only reuse an unchanged exit code
        # for a standalone invocation with literal arguments.
        if ($statements.Count -ne 1 -or $commands.Count -ne 1 -or $command.Redirections.Count -gt 0) { return }
        foreach ($element in $command.CommandElements) {
            if ($element -is [System.Management.Automation.Language.CommandParameterAst]) {
                if ($null -eq $element.Argument) { continue }
                $element = $element.Argument
            }
            if ($element -isnot [System.Management.Automation.Language.ConstantExpressionAst]) { return }
        }
        return $true
    }

    function global:prompt {
        $__daedalus_ok = $?
        $__daedalus_last_ec = $global:LASTEXITCODE
        $__daedalus_history = Microsoft.PowerShell.Core\Get-History -Count 1
        $__daedalus_esc = [char]0x1b
        $__daedalus_bel = [char]0x07

        if (-not $global:__daedalus_ps_first_prompt) {
            $__daedalus_ec = if (-not $__daedalus_ok) {
                $__daedalus_native = if ($__daedalus_history -and $__daedalus_history.Id -ne $global:__daedalus_ps_last_history_id) {
                    __daedalus_ps_native_history_command $__daedalus_history.CommandLine
                }
                # With no attributable command history, only a changed native code is fresh.
                if ($__daedalus_last_ec -and ($__daedalus_native -eq $true -or
                    ($null -eq $__daedalus_native -and $__daedalus_last_ec -ne $global:__daedalus_ps_previous_exit_code))) {
                    $__daedalus_last_ec
                } else {
                    1
                }
            } else {
                0
            }
            [Console]::Write("${__daedalus_esc}]133;D;${__daedalus_ec}${__daedalus_bel}")
        }
        $global:__daedalus_ps_first_prompt = $false
        $global:__daedalus_ps_previous_exit_code = $__daedalus_last_ec
        if ($__daedalus_history) { $global:__daedalus_ps_last_history_id = $__daedalus_history.Id }

        $__daedalus_host = if ($env:COMPUTERNAME) { $env:COMPUTERNAME } elseif ($env:HOSTNAME) { $env:HOSTNAME } else { 'localhost' }
        $__daedalus_encoded_path = __daedalus_ps_encode_path $PWD.ProviderPath
        [Console]::Write("${__daedalus_esc}]7;file://${__daedalus_host}${__daedalus_encoded_path}${__daedalus_bel}")
        [Console]::Write("${__daedalus_esc}]133;A${__daedalus_bel}")

        $__daedalus_prompt_text = if ($null -ne $global:__daedalus_ps_orig_prompt) {
            & $global:__daedalus_ps_orig_prompt
        } else {
            "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
        }
        "${__daedalus_prompt_text}${__daedalus_esc}]133;B${__daedalus_bel}"
    }

    Import-Module PSReadLine -ErrorAction SilentlyContinue
    if (Get-Module -Name PSReadLine) {
        Set-PSReadLineKeyHandler -Key Enter -ScriptBlock {
            param($key, $arg)
            [Microsoft.PowerShell.PSConsoleReadLine]::AcceptLine($key, $arg)
            [Console]::Write("$([char]0x1b)]133;C$([char]0x07)")
        }
    }
}

# Opt in from an attended prompt. This function owns the shell until it returns.
# No key handler, command evaluation or terminal input is involved in delivery.
if ($env:OS -eq "Windows_NT" -and $PSVersionTable.PSVersion -ge [version]"7.5" -and $env:DAEDALUS_HOST_PID) {
    function global:Connect-DaedalusCodex {
        [CmdletBinding()]
        param([Parameter(Mandatory)][string]$Executable)

        $ErrorActionPreference = 'Stop'
        if (-not [IO.Path]::IsPathFullyQualified($Executable) -or
            $Executable -notmatch '^[a-zA-Z]:\\' -or
            [IO.Path]::GetFileName($Executable) -ne 'codex.exe' -or
            -not [IO.File]::Exists($Executable) -or $PWD.Provider.Name -ne 'FileSystem') {
            throw 'Supply the full path of a trusted local codex.exe in a filesystem pane.'
        }
        if (-not ('Daedalus.PipePeer' -as [type])) {
            Add-Type -Namespace Daedalus -Name PipePeer -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll")]
public static extern bool GetNamedPipeClientProcessId(Microsoft.Win32.SafeHandles.SafePipeHandle pipe, out uint pid);
'@
        }
        $hostId = [uint32]$env:DAEDALUS_HOST_PID
        $options = [IO.Pipes.PipeOptions]::CurrentUserOnly -bor [IO.Pipes.PipeOptions]::Asynchronous
        $pipe = [IO.Pipes.NamedPipeServerStream]::new("daedalus-codex-$hostId-$PID", 'InOut', 1, 'Byte', $options)
        $utf8 = [Text.UTF8Encoding]::new($false, $true)
        $server = $null
        try {
            Write-Host "Waiting for a Codex alias on pane $env:DAEDALUS_PANE_ID (60 seconds). Ctrl+C disconnects."
            $connection = $pipe.WaitForConnectionAsync()
            $deadline = [DateTime]::UtcNow.AddSeconds(60)
            while (-not $connection.IsCompleted) {
                if ([DateTime]::UtcNow -gt $deadline) { return }
                Start-Sleep -Milliseconds 100
            }
            $connection.GetAwaiter().GetResult() | Out-Null
            $peer = [uint32]0
            if (-not [Daedalus.PipePeer]::GetNamedPipeClientProcessId($pipe.SafePipeHandle, [ref]$peer) -or $peer -ne $hostId) {
                throw 'Unrecognized Daedalus connection.'
            }
            $reader = [IO.StreamReader]::new($pipe, $utf8)
            if ($reader.ReadLine() -cne 'codex-v1') { return }
            $info = [Diagnostics.ProcessStartInfo]::new($Executable, 'app-server')
            $info.UseShellExecute = $false
            $info.WorkingDirectory = $PWD.ProviderPath
            $info.RedirectStandardInput = $true
            $info.RedirectStandardOutput = $true
            $info.StandardInputEncoding = $utf8
            $info.StandardOutputEncoding = $utf8
            $info.Environment.Remove('DAEDALUS_AUTH_TOKEN') | Out-Null
            $server = [Diagnostics.Process]::Start($info)
            function Send-AppRequest($obj) {
                $server.StandardInput.WriteLine((ConvertTo-Json -InputObject $obj -Depth 12 -Compress))
                $server.StandardInput.Flush()
            }
            Send-AppRequest @{id=1; method='initialize'; params=@{clientInfo=@{name='daedalus'; version='1'}}}
            $waiting = 1
            $thread = $null
            $turn = $null
            $next = 2
            $message = $server.StandardOutput.ReadLineAsync()
            $inputLine = $reader.ReadLineAsync()
            while ($true) {
                if ($message.IsCompleted) {
                    $line = $message.GetAwaiter().GetResult()
                    if ($null -eq $line) { return }
                    $message = $server.StandardOutput.ReadLineAsync()
                    $event = ConvertFrom-Json -InputObject $line -AsHashtable -DateKind String
                    if ($event.Contains('id') -and $event.method) {
                        # Never approve an action or accept a request for user input.
                        Write-Host 'Codex requested interactive approval. Closing this read-only session.'
                        $pipe.WriteByte(66)
                        return
                    }
                    if ($event.Contains('id') -and $event.id -eq $waiting) {
                        if ($event.error -or !$event.result) { throw 'Codex rejected the request.' }
                        if ($waiting -eq 1) {
                            Send-AppRequest @{method='initialized'; params=@{}}
                            $waiting = 2
                            Send-AppRequest @{id=2; method='thread/start'; params=@{sandbox='read-only';approvalPolicy='never';cwd=$info.WorkingDirectory}}
                        } elseif ($waiting -eq 2) {
                            $thread = $event.result.thread.id
                            if (!$thread) { throw 'Missing Codex thread.' }
                            $waiting = 0
                            Write-Host 'Codex ready (read-only).'
                            $pipe.WriteByte(82)
                        } else {
                            $turn = $event.result.turn.id
                            if (!$turn) { throw 'Missing Codex turn.' }
                            $waiting = 0
                            $pipe.WriteByte(65)
                        }
                    } elseif ($thread -and $event.params.threadId -ceq $thread -and $turn) {
                        if ($event.method -ceq 'item/completed' -and $event.params.turnId -ceq $turn -and
                            $event.params.item.type -ceq 'agentMessage') {
                            Write-Host ($event.params.item.text -replace '[\x00-\x08\x0b-\x1f\x7f-\x9f]', '')
                        }
                        if ($event.method -ceq 'turn/completed' -and $event.params.turn.id -ceq $turn) {
                            $turn = $null
                            if ($event.params.turn.status -ceq 'completed') { $pipe.WriteByte(67) }
                            else { $pipe.WriteByte(66) }
                        }
                    }
                } elseif ($inputLine.IsCompleted) {
                    $line = $inputLine.GetAwaiter().GetResult()
                    if ($null -eq $line -or $waiting -or $turn -or !$thread) { return }
                    $text = ConvertFrom-Json -InputObject $line -DateKind String
                    if ($text -isnot [string] -or !$text.Trim()) { return }
                    $next++
                    $waiting = $next
                    Send-AppRequest @{id=$next;method='turn/start';params=@{threadId=$thread;input=@(@{type='text';text=$text})}}
                    $inputLine = $reader.ReadLineAsync()
                } else {
                    [void][Threading.Tasks.Task]::WaitAny([Threading.Tasks.Task[]]@($message, $inputLine), 100)
                }
            }
        } finally {
            $pipe.Dispose()
            if ($server) {
                try { if (!$server.HasExited) { $server.Kill($true) } } finally { $server.Dispose() }
            }
        }
    }
}
