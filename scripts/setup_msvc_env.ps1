[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere -PathType Leaf)) {
    throw "vswhere.exe not found at $vswhere"
}

$vsPath = (& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath).Trim()
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrEmpty($vsPath)) {
    throw 'Visual Studio installation with MSVC x64 tools not found.'
}

$vcvars = Join-Path $vsPath 'VC\Auxiliary\Build\vcvars64.bat'
if (-not (Test-Path -LiteralPath $vcvars -PathType Leaf)) {
    throw "vcvars64.bat not found at $vcvars"
}

$envLines = & cmd.exe /d /s /c "`"$vcvars`" > nul && set"
if ($LASTEXITCODE -ne 0) {
    throw "vcvars64.bat exited with code $LASTEXITCODE."
}

$existingPaths = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
foreach ($entry in ($env:Path -split ';')) {
    if (-not [string]::IsNullOrWhiteSpace($entry)) {
        [void]$existingPaths.Add($entry.TrimEnd('\'))
    }
}

foreach ($line in $envLines) {
    $separator = $line.IndexOf('=')
    if ($separator -le 0) { continue }
    $name = $line.Substring(0, $separator)
    $value = $line.Substring($separator + 1)
    if ($value.Contains("`n") -or $value.Contains("`r")) { continue }
    if ($name -ieq 'Path') {
        foreach ($segment in ($value -split ';')) {
            if ([string]::IsNullOrWhiteSpace($segment)) { continue }
            if (-not $existingPaths.Contains($segment.TrimEnd('\'))) {
                if (-not [string]::IsNullOrEmpty($env:GITHUB_PATH)) {
                    Add-Content -LiteralPath $env:GITHUB_PATH -Value $segment
                }
                [void]$existingPaths.Add($segment.TrimEnd('\'))
            }
        }
    } elseif ([Environment]::GetEnvironmentVariable($name) -cne $value) {
        if (-not [string]::IsNullOrEmpty($env:GITHUB_ENV)) {
            Add-Content -LiteralPath $env:GITHUB_ENV -Value "$name=$value"
        }
    }
}
