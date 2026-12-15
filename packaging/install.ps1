param([switch]$Portable, [switch]$Quiet)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if ($env:OS -ne 'Windows_NT' -or [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
    throw 'Daedalus requires Windows x64.'
}

function Install-PortableClient($Source) {
    $parent = Join-Path $env:LOCALAPPDATA 'Daedalus'
    $dir = Join-Path $parent 'portable'
    $exe = Join-Path $dir 'daedalus-ui.exe'
    $marker = Join-Path $dir 'managed-v1'
    $content = "daedalus-ui-v1`n"
    foreach ($path in $parent, $dir, $exe, $marker) {
        if (Test-Path -LiteralPath $path) {
            $item = Get-Item -LiteralPath $path -Force
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw "Refusing link: $path"
            }
        }
    }
    if ((Test-Path -LiteralPath $exe) -or (Test-Path -LiteralPath $marker)) {
        if (!(Test-Path -LiteralPath $marker -PathType Leaf) -or [IO.File]::ReadAllText($marker) -cne $content) {
            throw "Refusing to overwrite unmanaged installation in $dir"
        }
    }
    [IO.Directory]::CreateDirectory($dir) | Out-Null
    $stage = Join-Path $dir ([IO.Path]::GetRandomFileName())
    try {
        [IO.File]::Copy($Source, $stage)
        if ([IO.File]::Exists($exe)) {
            [IO.File]::Replace($stage, $exe, "$stage.old")
            [IO.File]::Delete("$stage.old")
        } else {
            [IO.File]::Move($stage, $exe)
        }
        if (![IO.File]::Exists($marker)) {
            [IO.File]::WriteAllText($marker, $content, [Text.Encoding]::ASCII)
        }
        Write-Host "Installed $exe"
    } finally {
        [IO.File]::Delete($stage)
    }
}

$latest = Invoke-RestMethod -Uri 'https://api.github.com/repos/AraneaDev/daedalus/releases/latest'
if ($latest.tag_name -cnotmatch '\Av([0-9]+\.[0-9]+\.[0-9]+)\z') { throw 'Invalid release tag' }
$version = $Matches[1]
$asset = if ($Portable) { "daedalus-ui-$version-windows-x86_64.exe" } else { "daedalus-$version-x64.msi" }
$url = "https://github.com/AraneaDev/daedalus/releases/download/v$version/$asset"
$tmp = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $file = Join-Path $tmp $asset
    Invoke-WebRequest -UseBasicParsing -Uri "$url.sha256" -OutFile "$file.sha256"
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $file
    if (!(Get-Item -LiteralPath $file).Length) { throw "Empty download: $asset" }
    $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
    if ([IO.File]::ReadAllText("$file.sha256").TrimEnd("`r", "`n") -cne "$digest  $asset") {
        throw "SHA-256 verification failed for $asset"
    }
    if ($Portable) {
        Install-PortableClient $file
    } else {
        $arguments = "/i `"$file`" /norestart"
        if ($Quiet) { $arguments += " /qn /L*v `"$env:TEMP\daedalus-msi-install.log`"" }
        $proc = Start-Process msiexec -ArgumentList $arguments -Wait -PassThru
        if ($proc.ExitCode -ne 0) { throw "Installer exited with $($proc.ExitCode)" }
    }
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force
}
