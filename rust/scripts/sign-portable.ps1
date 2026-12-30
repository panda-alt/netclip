[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$PackageDirectory,
    [Parameter(Mandatory)][string]$Thumbprint,
    [ValidateSet('CurrentUser','LocalMachine')][string]$Store = 'CurrentUser',
    [string]$TimestampUrl,
    [string]$SignToolPath,
    [switch]$LocalSelfSigned
)
$ErrorActionPreference = 'Stop'
$thumb = ($Thumbprint -replace '\s', '').ToUpperInvariant()
if ($thumb -notmatch '^[0-9A-F]{40}$') { throw 'Expected a 40-digit certificate thumbprint.' }
if (-not $TimestampUrl -and -not $LocalSelfSigned) { throw 'RFC 3161 TimestampUrl is required for release signing.' }
if ($TimestampUrl) {
    $uri = $null
    if (-not [Uri]::TryCreate($TimestampUrl, [UriKind]::Absolute, [ref]$uri) -or $uri.Scheme -notin @('http','https')) {
        throw 'TimestampUrl must be an absolute HTTP or HTTPS RFC 3161 endpoint.'
    }
}
$cert = Get-Item -LiteralPath ("Cert:\{0}\My\{1}" -f $Store,$thumb)
$now = Get-Date
if (-not $cert.HasPrivateKey -or $cert.NotBefore -gt $now -or $cert.NotAfter -le $now) {
    throw 'Certificate must be currently valid and have a private key.'
}
$eku = @($cert.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.37' } | ForEach-Object { $_.EnhancedKeyUsages } | ForEach-Object { $_.Value })
if ($eku -notcontains '1.3.6.1.5.5.7.3.3') { throw 'Certificate lacks Code Signing EKU.' }
if ($cert.Subject -eq $cert.Issuer -and -not $LocalSelfSigned) { throw 'Self-signed certificates require explicit LocalSelfSigned.' }
if (-not $SignToolPath) {
    $command = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($command) { $SignToolPath = $command.Source }
    else {
        $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
        $candidates = @(Get-ChildItem -LiteralPath $kits -Directory -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
            Sort-Object { [version]$_.Name } -Descending |
            ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
            Where-Object { Test-Path -LiteralPath $_ -PathType Leaf })
        if ($candidates.Count) { $SignToolPath = $candidates[0] }
    }
}
if (-not $SignToolPath -or -not (Test-Path -LiteralPath $SignToolPath -PathType Leaf)) { throw 'SignTool not found. Install Windows SDK or provide SignToolPath.' }
$package = (Resolve-Path -LiteralPath $PackageDirectory).Path
$files = @('netclip.exe','netclip-settings.exe') | ForEach-Object { Join-Path $package $_ }
foreach ($file in $files) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing executable: $file" }
    if ((Get-AuthenticodeSignature -LiteralPath $file).Status -ne 'NotSigned') { throw "Expected unsigned executable: $file" }
}
foreach ($file in $files) {
    $signArgs = @('sign','/sha1',$thumb,'/s','My','/fd','SHA256')
    if ($Store -eq 'LocalMachine') { $signArgs += '/sm' }
    if ($TimestampUrl) { $signArgs += @('/tr',$TimestampUrl,'/td','SHA256') }
    $signArgs += $file
    & $SignToolPath @signArgs
    if ($LASTEXITCODE -ne 0) { throw "SignTool signing failed: $file" }
}
foreach ($file in $files) {
    $verifyArgs = @('verify','/pa','/all')
    if ($TimestampUrl) { $verifyArgs += '/tw' }
    $verifyArgs += $file
    & $SignToolPath @verifyArgs
    if ($LASTEXITCODE -ne 0) { throw "Authenticode verification failed: $file. Trust must be configured explicitly." }
    $signature = Get-AuthenticodeSignature -LiteralPath $file
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $thumb) {
        throw "Signature status or signer mismatch: $file"
    }
    if ($TimestampUrl -and -not $signature.TimeStamperCertificate) { throw "Timestamp missing: $file" }
}
Write-Host "Verified Authenticode signatures for both executables. Thumbprint: $thumb"
