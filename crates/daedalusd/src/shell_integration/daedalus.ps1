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
