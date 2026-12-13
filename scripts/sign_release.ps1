[CmdletBinding()]
param([Parameter(Mandatory)][string[]]$Files)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ([string]::IsNullOrEmpty($env:WSLDESKTOP_SIGNING_CERTIFICATE_BASE64)) { return }
$signingTool = $env:WSLDESKTOP_SIGNTOOL
if ([string]::IsNullOrEmpty($signingTool)) {
    $signingTool = (Get-Command signtool.exe -ErrorAction Stop).Source
}
$signingTemp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$certificateFile = Join-Path $signingTemp ('wsldesktop-signing-' + [Guid]::NewGuid().ToString('N') + '.pfx')
try {
    [IO.File]::WriteAllBytes($certificateFile, [Convert]::FromBase64String($env:WSLDESKTOP_SIGNING_CERTIFICATE_BASE64))
    $timestampUrl = $env:WSLDESKTOP_TIMESTAMP_URL
    if ([string]::IsNullOrEmpty($timestampUrl)) { $timestampUrl = 'http://timestamp.digicert.com' }
    foreach ($file in $Files) {
        $resolvedFile = (Resolve-Path -LiteralPath $file).Path
        $signArguments = @('sign', '/fd', 'SHA256', '/f', $certificateFile, '/tr', $timestampUrl, '/td', 'SHA256')
        if (-not [string]::IsNullOrEmpty($env:WSLDESKTOP_SIGNING_CERTIFICATE_PASSWORD)) {
            $signArguments += @('/p', $env:WSLDESKTOP_SIGNING_CERTIFICATE_PASSWORD)
        }
        & $signingTool @signArguments $resolvedFile
        if ($LASTEXITCODE -ne 0) { throw 'Code signing failed.' }
        if ((Get-AuthenticodeSignature -LiteralPath $resolvedFile).Status -ne 'Valid') { throw 'Signed artifact verification failed.' }
    }
} finally {
    if ([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($certificateFile)).TrimEnd('\') -ne $signingTemp.TrimEnd('\')) {
        throw 'Signing certificate cleanup escaped its temporary directory.'
    }
    if (Test-Path -LiteralPath $certificateFile) { Remove-Item -LiteralPath $certificateFile -Force }
}
