[CmdletBinding()]
param(
    [string]$InnoCompiler = $env:WSLDESKTOP_ISCC,
    [string]$Version,
    [string]$OutputDirectory,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repositoryRoot = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $repositoryRoot
try {
    $versionArguments = @('scripts/package_release.py', '--print-version')
    if (-not [string]::IsNullOrEmpty($Version)) { $versionArguments += @('--version', $Version) }
    $releaseVersion = (& python @versionArguments).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Could not resolve the release version.' }
    if ($env:GITHUB_REF_TYPE -eq 'tag' -and $env:GITHUB_REF_NAME -ne ('v' + $releaseVersion)) {
        throw 'The release tag differs from the Cargo package version.'
    }
    if (-not $SkipBuild) {
        & cargo dist-build
        if ($LASTEXITCODE -ne 0) { throw 'Static Release build failed.' }
    }
    $executable = Join-Path $repositoryRoot 'target\x86_64-pc-windows-msvc\release\wsldesktop.exe'
    & python scripts/check_pe.py $executable --version $releaseVersion --require-static-crt
    if ($LASTEXITCODE -ne 0) { throw 'Release PE validation failed.' }
    if ([string]::IsNullOrEmpty($InnoCompiler)) { $InnoCompiler = (Get-Command ISCC.exe -ErrorAction Stop).Source }
    $compiler = (Resolve-Path -LiteralPath $InnoCompiler).Path
    $stage = Join-Path $repositoryRoot 'target\packaging-stage'
    if ([string]::IsNullOrEmpty($OutputDirectory)) { $OutputDirectory = Join-Path $repositoryRoot 'dist' }
    $output = [IO.Path]::GetFullPath($OutputDirectory)
    New-Item -ItemType Directory -Path $stage,$output -Force | Out-Null
    Copy-Item -LiteralPath $executable -Destination (Join-Path $stage 'wsldesktop.exe')
    Copy-Item -LiteralPath (Join-Path $repositoryRoot 'LICENSE') -Destination (Join-Path $stage 'LICENSE')
    Copy-Item -LiteralPath (Join-Path $repositoryRoot 'crates\wsldesktop-app\assets\app-icon.ico') -Destination (Join-Path $stage 'app-icon.ico')
    & (Join-Path $PSScriptRoot 'sign_release.ps1') -Files (Join-Path $stage 'wsldesktop.exe')
    $numericVersion = $releaseVersion.Split('-')[0]
    & $compiler /Qp ('/DAppVersion=' + $releaseVersion) ('/DNumericVersion=' + $numericVersion) ('/DSourceDir=' + $stage) ('/DOutputDir=' + $output) packaging\inno\wsldesktop.iss
    if ($LASTEXITCODE -ne 0) { throw 'Inno Setup compilation failed.' }
    $installer = Join-Path $output ('WSLDesktop-' + $releaseVersion + '-x64-setup.exe')
    & (Join-Path $PSScriptRoot 'sign_release.ps1') -Files $installer
    & python scripts/package_release.py --version $releaseVersion --executable (Join-Path $stage 'wsldesktop.exe') --installer $installer --output $output
    if ($LASTEXITCODE -ne 0) { throw 'Release artifact packaging failed.' }
} finally {
    Pop-Location
}
