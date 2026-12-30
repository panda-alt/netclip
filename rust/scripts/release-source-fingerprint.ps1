# Fingerprint release inputs for the explicitly recorded binary-reuse baseline.
function Get-ReleaseSourceFingerprint([string]$Root) {
    $rootPath = [IO.Path]::GetFullPath($Root).TrimEnd('\')
    $files = @(Get-Item -LiteralPath (Join-Path $rootPath 'Cargo.toml'),(Join-Path $rootPath 'Cargo.lock'),(Join-Path $rootPath 'gpui-spike/Cargo.toml'),(Join-Path $rootPath 'gpui-spike/Cargo.lock'))
    foreach ($dir in @('crates','src','gpui-spike/src','gpui-spike/assets')) {
        $location = Join-Path $rootPath $dir
        if (Test-Path -LiteralPath $location) {
            $files += @(Get-ChildItem -LiteralPath $location -Recurse -File -Force)
        }
    }
    $entries = foreach ($file in $files) {
        $relative = $file.FullName.Substring($rootPath.Length + 1).Replace('\','/')
        "$relative $((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash)"
    }
    [Array]::Sort($entries, [StringComparer]::Ordinal)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [Text.Encoding]::UTF8.GetBytes(($entries -join "`n"))
        return ([BitConverter]::ToString($sha.ComputeHash($bytes))).Replace('-','')
    } finally { $sha.Dispose() }
}
