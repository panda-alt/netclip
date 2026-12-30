[CmdletBinding()]
param(
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '..\..\dist-rust\netclip'),
    [switch]$Force,
    [switch]$ReuseV11Executables,
    [string]$SigningThumbprint,
    [ValidateSet('CurrentUser','LocalMachine')][string]$SigningStore = 'CurrentUser',
    [string]$TimestampUrl,
    [string]$SignToolPath,
    [switch]$LocalSelfSigned
)
$ErrorActionPreference = 'Stop'
if (-not $SigningThumbprint -and ($TimestampUrl -or $SignToolPath -or $LocalSelfSigned -or $PSBoundParameters.ContainsKey('SigningStore'))) {
    throw 'Signing options require SigningThumbprint.'
}
if ($SigningThumbprint) {
    if (($SigningThumbprint -replace '\s','') -notmatch '^[0-9A-Fa-f]{40}$') { throw 'Expected a 40-digit certificate thumbprint.' }
    if (-not $TimestampUrl -and -not $LocalSelfSigned) { throw 'RFC 3161 TimestampUrl is required for release signing.' }
    if ($TimestampUrl) {
        $timestampUri = $null
        if (-not [Uri]::TryCreate($TimestampUrl, [UriKind]::Absolute, [ref]$timestampUri) -or $timestampUri.Scheme -notin @('http','https')) {
            throw 'TimestampUrl must be an absolute HTTP or HTTPS RFC 3161 endpoint.'
        }
    }
}
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$repo = (Resolve-Path (Join-Path $root '..')).Path
$cargo = (Get-Command cargo.exe -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
if (-not (Test-Path -LiteralPath $cargo)) { throw 'cargo.exe not found' }
function Assert-PlainPath([string]$Path) {
    $current = [IO.Path]::GetFullPath($Path)
    while ($current) {
        if (Test-Path -LiteralPath $current) {
            $item = Get-Item -LiteralPath $current -Force
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Reparse point not allowed: $current" }
        }
        $next = [IO.Path]::GetDirectoryName($current)
        if ($next -eq $current) { break }
        $current = $next
    }
}
function Get-BuiltExecutable([string]$Manifest, [string]$Target, [string]$Package) {
    $found = @()
    & $cargo build --manifest-path $Manifest --release --locked -p $Package --message-format=json | ForEach-Object {
        $record = $_ | ConvertFrom-Json
        if ($record.reason -eq 'compiler-message' -and $record.message.rendered) {
            [Console]::Error.Write($record.message.rendered)
        }
        if ($record.reason -eq 'compiler-artifact' -and $record.target.name -eq $Target -and $record.executable) {
            $found += $record.executable
        }
    }
    if ($LASTEXITCODE -ne 0 -or $found.Count -ne 1) { throw "Build failed or ambiguous executable: $Target" }
    if (-not (Test-Path -LiteralPath $found[0] -PathType Leaf)) { throw "Executable missing: $Target" }
    return $found[0]
}
$output = [IO.Path]::GetFullPath($OutputDirectory).TrimEnd('\')
$parent = [IO.Path]::GetDirectoryName($output)
if (-not $parent -or $output -eq $repo -or $output -eq $root -or $repo.StartsWith($output + '\',[StringComparison]::OrdinalIgnoreCase)) {
    throw 'Unsafe output directory'
}
Assert-PlainPath $output
if (Test-Path -LiteralPath $output) {
    if (-not $Force) { throw 'Output exists. Use -Force to replace it.' }
    if (-not (Test-Path -LiteralPath (Join-Path $output '.netclip-package') -PathType Leaf)) { throw 'Existing output is not a marked Netclip package' }
}
if ($ReuseV11Executables) {
    . (Join-Path $PSScriptRoot 'release-source-fingerprint.ps1')
    $baseline = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'v11-reuse-baseline.json') -Raw | ConvertFrom-Json
    if ((Get-ReleaseSourceFingerprint $root) -ne $baseline.sourceFingerprint) {
        throw 'Release source changed since the recorded v11 reuse baseline. Build fresh executables.'
    }
    $v11 = Join-Path $repo 'dist-rust\netclip-v11'
    Assert-PlainPath $v11
    $v11Manifest = Get-Content -LiteralPath (Join-Path $v11 'netclip-signing.json') -Raw | ConvertFrom-Json
    if ($v11Manifest.status -ne 'unsigned') { throw 'Expected unsigned v11 release.' }
    foreach ($name in @('netclip.exe','netclip-settings.exe')) {
        $path = Join-Path $v11 $name
        if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $baseline.files.$name -or
            $v11Manifest.files.$name -ne $baseline.files.$name -or
            (Get-AuthenticodeSignature -LiteralPath $path).Status -ne 'NotSigned') {
            throw "V11 executable verification failed: $name"
        }
    }
    $backend = Join-Path $v11 'netclip.exe'
    $settings = Join-Path $v11 'netclip-settings.exe'
} else {
    $oldFlags = $env:RUSTFLAGS
    $oldEncoded = $env:CARGO_ENCODED_RUSTFLAGS
    try {
        if ($null -ne $oldEncoded) {
            $env:CARGO_ENCODED_RUSTFLAGS = $oldEncoded + [char]0x1f + '-C' + [char]0x1f + 'target-feature=+crt-static'
        } else { $env:RUSTFLAGS = ($oldFlags + ' -C target-feature=+crt-static').Trim() }
        $backend = Get-BuiltExecutable (Join-Path $root 'Cargo.toml') 'netclip' 'netclip-app'
        $settings = Get-BuiltExecutable (Join-Path $root 'gpui-spike\Cargo.toml') 'netclip-settings' 'netclip-settings'
    } finally {
        $env:RUSTFLAGS = $oldFlags
        $env:CARGO_ENCODED_RUSTFLAGS = $oldEncoded
    }
}
New-Item -ItemType Directory -Force -Path $parent | Out-Null
Assert-PlainPath $parent
$stage = [IO.Path]::GetFullPath((Join-Path $parent ('.netclip-stage-' + [guid]::NewGuid().ToString('N'))))
if ([IO.Path]::GetDirectoryName($stage) -ne $parent) { throw 'Unsafe staging path' }
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    Copy-Item -LiteralPath $backend -Destination (Join-Path $stage 'netclip.exe')
    Copy-Item -LiteralPath $settings -Destination (Join-Path $stage 'netclip-settings.exe')
    if ($SigningThumbprint) {
        & (Join-Path $PSScriptRoot 'sign-portable.ps1') -PackageDirectory $stage -Thumbprint $SigningThumbprint -Store $SigningStore -TimestampUrl $TimestampUrl -SignToolPath $SignToolPath -LocalSelfSigned:$LocalSelfSigned
    } else {
        Write-Warning 'Building an UNSIGNED package. No signing certificate was configured.'
    }
    $hashes = @{}
    foreach ($name in @('netclip.exe','netclip-settings.exe')) {
        $hashes[$name] = (Get-FileHash -LiteralPath (Join-Path $stage $name) -Algorithm SHA256).Hash
    }
    $signing = @{
        status = $(if ($SigningThumbprint) { 'verified' } else { 'unsigned' })
        thumbprint = $(if ($SigningThumbprint) { ($SigningThumbprint -replace '\s','').ToUpperInvariant() } else { $null })
        files = $hashes
    }
    $signing | ConvertTo-Json -Depth 4 | Set-Content -Encoding UTF8 -LiteralPath (Join-Path $stage 'netclip-signing.json')
    Copy-Item -LiteralPath (Join-Path $root '..\config.example.toml') -Destination $stage
    Copy-Item -LiteralPath (Join-Path $root '..\LICENSE') -Destination $stage
    Copy-Item -LiteralPath (Join-Path $root '..\doc\rust-rewrite\THIRD_PARTY_NOTICES.md') -Destination $stage
    Copy-Item -LiteralPath (Join-Path $root '..\doc\rust-rewrite\QA-1.12.md') -Destination $stage
    Copy-Item -LiteralPath (Join-Path $root '..\doc\rust-rewrite\PORTABLE.md') -Destination (Join-Path $stage 'README.md')
    'netclip-portable-v1' | Set-Content -Encoding ascii (Join-Path $stage '.netclip-package')
    if (Test-Path -LiteralPath $output) {
        Assert-PlainPath $output
        $backup = [IO.Path]::GetFullPath($output + '.backup-' + [guid]::NewGuid().ToString('N'))
        if ([IO.Path]::GetDirectoryName($backup) -ne $parent) { throw 'Unsafe backup path' }
        Move-Item -LiteralPath $output -Destination $backup
        try { Move-Item -LiteralPath $stage -Destination $output }
        catch { Move-Item -LiteralPath $backup -Destination $output; throw }
        Write-Host "Previous package preserved at $backup"
    } else { Move-Item -LiteralPath $stage -Destination $output }
    Write-Host "Portable package: $output"
} finally {
    if ([IO.Path]::GetDirectoryName($stage) -eq $parent -and (Test-Path -LiteralPath $stage)) {
        Assert-PlainPath $stage
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}
