[CmdletBinding()]
param(
    [string]$PackageDirectory = (Join-Path $PSScriptRoot '..\..\dist-rust\netclip'),
    [string]$ArchivePath = (Join-Path $PSScriptRoot '..\..\dist-rust\netclip.zip')
)
$ErrorActionPreference = 'Stop'
$package = (Resolve-Path -LiteralPath $PackageDirectory).Path
$archive = [IO.Path]::GetFullPath($ArchivePath)
if (-not (Test-Path -LiteralPath (Join-Path $package '.netclip-package') -PathType Leaf)) {
    throw 'Not a marked Netclip package'
}
if ($archive.StartsWith($package.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Archive must be outside the package'
}
if (Test-Path -LiteralPath $archive) { throw 'Archive already exists. Choose a new path.' }
if (Test-Path -LiteralPath ($archive + '.sha256')) { throw 'Archive hash already exists. Choose a new path.' }
$items = @(Get-Item -LiteralPath $package -Force) + @(Get-ChildItem -LiteralPath $package -Recurse -Force)
foreach ($item in $items) {
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Reparse point not allowed: $($item.FullName)" }
    if ($item.Name -in @('config.toml','third-party-licenses','DEPENDENCY_LICENSES.md')) {
        throw "Local configuration or legacy license output not allowed: $($item.FullName)"
    }
    if (-not $item.PSIsContainer -and $item.Extension -in @('.pfx','.p12','.key','.pem','.p8','.snk')) {
        throw "Potential private key file not allowed: $($item.FullName)"
    }
}
$manifest = Get-Content -LiteralPath (Join-Path $package 'netclip-signing.json') -Raw | ConvertFrom-Json
if ($manifest.status -notin @('unsigned','verified')) { throw 'Invalid signing status.' }
foreach ($name in @('netclip.exe','netclip-settings.exe')) {
    $file = Join-Path $package $name
    if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $manifest.files.$name) { throw "Hash mismatch: $name" }
    $signature = Get-AuthenticodeSignature -LiteralPath $file
    if ($manifest.status -eq 'verified') {
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $manifest.thumbprint) { throw "Signature verification failed: $name" }
    } elseif ($signature.Status -ne 'NotSigned') { throw "Unexpected signature: $name" }
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$temp = $archive + '.tmp-' + [guid]::NewGuid().ToString('N')
try {
    [IO.Compression.ZipFile]::CreateFromDirectory($package, $temp, [IO.Compression.CompressionLevel]::Optimal, $true)
    [IO.File]::Move($temp, $archive)
    $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    "$hash  $([IO.Path]::GetFileName($archive))" | Set-Content -Encoding ascii -LiteralPath ($archive + '.sha256')
    Write-Host "Portable archive: $archive"
} finally {
    if (Test-Path -LiteralPath $temp -PathType Leaf) { Remove-Item -LiteralPath $temp -Force }
}
