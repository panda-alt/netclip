$ErrorActionPreference = 'Stop'
$python = (Get-Command python.exe -ErrorAction Stop).Source
& $python (Join-Path $PSScriptRoot 'generate-notices.py')
if ($LASTEXITCODE -ne 0) { throw 'License generation failed.' }
