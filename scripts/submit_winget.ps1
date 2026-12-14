[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$ManifestDirectory,
    [string]$ManifestArchive,
    [switch]$RequireToken
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$WingetCreateVersion = 'v1.28.1.0'
$WingetCreateUrl = "https://github.com/microsoft/winget-create/releases/download/$WingetCreateVersion/wingetcreate.exe"
$WingetCreateSha256 = '63D980BA79E97042395BD6EB5992C2DB9E01E9E7A8A22958A95C288F27310413'
$ExpectedManifestFiles = @(
    'HuangHanye.WSLDesktop.installer.yaml',
    'HuangHanye.WSLDesktop.locale.en-US.yaml',
    'HuangHanye.WSLDesktop.yaml'
)

if ($Version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {
    throw "WinGet submission requires a stable numeric semantic version (got '$Version')."
}

$hasDirectory = -not [string]::IsNullOrEmpty($ManifestDirectory)
$hasArchive = -not [string]::IsNullOrEmpty($ManifestArchive)
if ($hasDirectory -eq $hasArchive) {
    throw 'Specify exactly one of -ManifestDirectory or -ManifestArchive.'
}

if ([string]::IsNullOrEmpty($env:WINGET_CREATE_GITHUB_TOKEN)) {
    $message = "Skipping WinGet community repository submission for v$Version because the WINGET_TOKEN secret is not configured. Add a GitHub PAT (public_repo scope) as repository secret WINGET_TOKEN, then run the 'WinGet submission' workflow for tag v$Version."
    if ($RequireToken) {
        throw 'WINGET_CREATE_GITHUB_TOKEN is not set. Configure the WINGET_TOKEN repository secret with public_repo scope.'
    }
    Write-Warning $message
    if (-not [string]::IsNullOrEmpty($env:GITHUB_STEP_SUMMARY)) {
        Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "### WinGet submission skipped`n`n$message`n"
    }
    return
}

$tempBase = if (-not [string]::IsNullOrEmpty($env:RUNNER_TEMP)) { $env:RUNNER_TEMP } else { [IO.Path]::GetTempPath() }
$workRoot = Join-Path ([IO.Path]::GetFullPath($tempBase)) ('wsldesktop-winget-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $workRoot -Force | Out-Null

try {
    if ($hasArchive) {
        $resolvedArchive = (Resolve-Path -LiteralPath $ManifestArchive).Path
        $resolvedManifestDir = Join-Path $workRoot 'manifests'
        New-Item -ItemType Directory -Path $resolvedManifestDir -Force | Out-Null
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $archive = [IO.Compression.ZipFile]::OpenRead($resolvedArchive)
        try {
            $entryNames = @($archive.Entries | ForEach-Object { $_.FullName } | Sort-Object)
            if (($entryNames -join ',') -ne (($ExpectedManifestFiles | Sort-Object) -join ',')) {
                throw "Winget manifest archive entries did not match expected manifest set: $($entryNames -join ', ')"
            }
            foreach ($entry in $archive.Entries) {
                $targetPath = Join-Path $resolvedManifestDir $entry.FullName
                $stream = $entry.Open()
                try {
                    $output = [IO.File]::Create($targetPath)
                    try {
                        $stream.CopyTo($output)
                    } finally {
                        $output.Dispose()
                    }
                } finally {
                    $stream.Dispose()
                }
            }
        } finally {
            $archive.Dispose()
        }
    } else {
        $resolvedManifestDir = (Resolve-Path -LiteralPath $ManifestDirectory).Path
        foreach ($file in $ExpectedManifestFiles) {
            $candidate = Join-Path $resolvedManifestDir $file
            if (-not (Test-Path -LiteralPath $candidate -PathType Leaf)) {
                throw "Expected winget manifest file is missing: $file"
            }
        }
    }

    $installerUrl = "https://github.com/huanghanye0/wsldesktop/releases/download/v$Version/WSLDesktop-$Version-x64-setup.exe"
    $head = Invoke-WebRequest -Uri $installerUrl -Method Head -MaximumRedirection 10 -TimeoutSec 60
    if ($head.StatusCode -ne 200) {
        throw "Published installer URL returned HTTP $($head.StatusCode): $installerUrl"
    }

    $wingetCreate = Join-Path $workRoot 'wingetcreate.exe'
    Invoke-WebRequest -Uri $WingetCreateUrl -OutFile $wingetCreate -TimeoutSec 120
    $actualHash = (Get-FileHash -LiteralPath $wingetCreate -Algorithm SHA256).Hash.ToUpperInvariant()
    if ($actualHash -ne $WingetCreateSha256) {
        throw "wingetcreate.exe SHA-256 mismatch: expected $WingetCreateSha256, got $actualHash"
    }
    if ((Get-AuthenticodeSignature -LiteralPath $wingetCreate).Status -ne 'Valid') {
        throw 'wingetcreate.exe Authenticode signature is invalid.'
    }

    $previousRollForward = [Environment]::GetEnvironmentVariable('DOTNET_ROLL_FORWARD', 'Process')
    if ([string]::IsNullOrEmpty($previousRollForward)) {
        $env:DOTNET_ROLL_FORWARD = 'Major'
    }
    try {
        & $wingetCreate submit --no-open --prtitle ("New version: HuangHanye.WSLDesktop version $Version") $resolvedManifestDir
        if ($LASTEXITCODE -ne 0) {
            throw "wingetcreate submit exited with code $LASTEXITCODE."
        }
    } finally {
        if ([string]::IsNullOrEmpty($previousRollForward)) {
            Remove-Item Env:DOTNET_ROLL_FORWARD -ErrorAction SilentlyContinue
        } else {
            $env:DOTNET_ROLL_FORWARD = $previousRollForward
        }
    }

    if (-not [string]::IsNullOrEmpty($env:GITHUB_STEP_SUMMARY)) {
        $summary = '### WinGet submission completed' + "`n`n" + ('Submitted `HuangHanye.WSLDesktop` version `{0}` to `microsoft/winget-pkgs`.' -f $Version) + "`n"
        Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $summary
    }
} finally {
    if (Test-Path -LiteralPath $workRoot) {
        Remove-Item -LiteralPath $workRoot -Recurse -Force
    }
}
