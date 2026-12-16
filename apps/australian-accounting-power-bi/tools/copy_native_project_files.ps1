# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.

param([hashtable]$Copy, [string]$SourceRoot, [string]$Project)

# Keep the calling shell's collation and JSON writer for the inventory.
$command = if ([IO.Path]::DirectorySeparatorChar -eq '\') { 'power-bi-prepare.exe' } else { 'power-bi-prepare' }
if ($PSScriptRoot.StartsWith('\\') -or $PSScriptRoot.StartsWith('Z:', [StringComparison]::OrdinalIgnoreCase)) { return }
$directory = (Get-Item -LiteralPath $PSScriptRoot).Parent.FullName
foreach ($part in @('target', 'release', $command)) {
    $directory = Join-Path $directory $part
    $entry = Get-Item -LiteralPath $directory -ErrorAction SilentlyContinue
    if (-not $entry -or ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return }
}
if ($entry.PSIsContainer) { return }
$PSNativeCommandUseErrorActionPreference = $false
if ([IO.Path]::DirectorySeparatorChar -eq '/') {
    if (-not [IO.File]::Exists('/usr/bin/test')) { return }
    & /usr/bin/test -x $directory
    if ($LASTEXITCODE -ne 0) { return }
}

$ordered = @($Copy.Pending | Sort-Object FullName)
# A literal backslash in a Unix filename must reach the copier unchanged.
$paths = [string[]]@($ordered | ForEach-Object { $_.FullName.Substring($SourceRoot.Length + 1).Replace([IO.Path]::DirectorySeparatorChar, '/') })
$OutputEncoding = [Text.UTF8Encoding]::new($false, $true)
$selection = ConvertTo-Json -InputObject $paths -Compress
try { $null = $OutputEncoding.GetByteCount($selection) } catch [Text.EncoderFallbackException] { return }
$hashes = @($selection | & $directory $SourceRoot $Project)
if ($LASTEXITCODE -eq 3) { return }
if ($LASTEXITCODE -ne 0) { throw 'Native project copying failed.' }
if ($hashes.Count -ne $paths.Count -or @($hashes -cnotmatch '^[0-9a-f]{64}$').Count) { throw 'Incomplete native project inventory.' }

$Copy.Inventory = @(for ($index = 0; $index -lt $paths.Count; $index++) {
    [ordered]@{ path = $paths[$index]; source_sha256 = $hashes[$index] }
})
$Copy.Pending = @()
