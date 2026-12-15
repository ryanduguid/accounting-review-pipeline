# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.

<#
.SYNOPSIS
Verified user-local installer for Monthly Close Controls (close-control).

.DESCRIPTION
Downloads an explicit monthly-close-control-plane release archive and its
SHA256SUMS manifest, verifies the archive SHA-256 digest in script code before
inspecting and extracting close-control.exe, and installs into a user-local
directory with no privilege escalation.
#>

[CmdletBinding()]
param(
    [string]$Version = "1.6.1",
    [string]$InstallDir,
    [switch]$VerifyAttestation,
    [string]$SourceDigest,
    [string]$SignerDigest,
    [string]$ReleaseBaseUrl
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
if (Get-Variable -Name PSNativeCommandUseErrorActionPreference -ErrorAction SilentlyContinue) {
    $PSNativeCommandUseErrorActionPreference = $false
}

$script:Repo = "ryanduguid/accounting-review-pipeline"
$script:TagPrefix = "monthly-close-control-plane"
$script:AssetStem = "monthly-close-control-plane"
$script:BinaryName = "close-control.exe"
$script:BinaryIdentity = "close-control"
$script:SignerWorkflow = "ryanduguid/release-policy/.github/workflows/release-binary.yml"

function Assert-StrictVersion {
    param([Parameter(Mandatory = $true)][string]$Value)
    if ($Value -cnotmatch '\A(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\z') {
        throw "Invalid version '$Value': expected strict MAJOR.MINOR.PATCH (never 'latest')."
    }
}

function Assert-HexDigest {
    param(
        [Parameter(Mandatory = $true)][string]$Label,
        [Parameter(Mandatory = $true)][string]$Value,
        [Parameter(Mandatory = $true)][int]$Length
    )
    if ($Value.Length -ne $Length -or $Value -cnotmatch '\A[0-9a-fA-F]+\z') {
        throw "Invalid ${Label}: expected $Length hexadecimal characters."
    }
}

function Resolve-CloseControlTarget {
    param(
        [Parameter(Mandatory = $true)][bool]$RunningOnWindows,
        [Parameter(Mandatory = $true)][string]$Architecture
    )
    if (-not $RunningOnWindows) {
        throw "Unsupported OS for install.ps1. Use install.sh on Linux and macOS."
    }
    switch ($Architecture.ToUpperInvariant()) {
        "X64" { return "x86_64-pc-windows-msvc" }
        "AMD64" { return "x86_64-pc-windows-msvc" }
        "ARM64" { return "aarch64-pc-windows-msvc" }
        default {
            throw "Unsupported Windows architecture '$Architecture'. Supported Windows architectures are X64/AMD64 and ARM64."
        }
    }
}

function Get-HostWindowsArchitecture {
    try {
        return [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    }
    catch {
        if ($env:PROCESSOR_ARCHITEW6432) {
            return $env:PROCESSOR_ARCHITEW6432
        }
        if ($env:PROCESSOR_ARCHITECTURE) {
            return $env:PROCESSOR_ARCHITECTURE
        }
        throw "Unable to determine Windows processor architecture."
    }
}

function Resolve-ReleaseBaseUrl {
    param(
        [Parameter(Mandatory = $true)][string]$ResolvedVersion,
        [string]$OverrideUrl
    )
    $candidate = $OverrideUrl
    if ([string]::IsNullOrWhiteSpace($candidate)) {
        $candidate = $env:CLOSE_CONTROL_RELEASE_BASE_URL
    }
    if ([string]::IsNullOrWhiteSpace($candidate)) {
        return "https://github.com/$($script:Repo)/releases/download/$($script:TagPrefix)/v$ResolvedVersion"
    }

    $trimmed = $candidate.TrimEnd('/')
    if ($trimmed -match '[\r\n\t?#\s]') {
        throw "Invalid release base URL '$candidate': whitespace, query strings and fragments are not allowed."
    }

    $parsed = $null
    if (-not [System.Uri]::TryCreate($trimmed, [System.UriKind]::Absolute, [ref]$parsed)) {
        throw "Invalid release base URL '$candidate': unable to parse absolute URI."
    }
    if (-not [string]::IsNullOrEmpty($parsed.UserInfo) -or $trimmed -match '\Ahttps?://[^/]*@') {
        throw "Invalid release base URL '$candidate': userinfo is not allowed."
    }
    if (-not [string]::IsNullOrEmpty($parsed.Query) -or -not [string]::IsNullOrEmpty($parsed.Fragment)) {
        throw "Invalid release base URL '$candidate': query strings and fragments are not allowed."
    }

    switch ($parsed.Scheme.ToLowerInvariant()) {
        "file" {
            if ($parsed.IsUnc -or
                $trimmed -match '\Afile:////' -or
                -not [string]::IsNullOrEmpty($parsed.Host) -or
                [string]::IsNullOrWhiteSpace($parsed.LocalPath) -or
                $parsed.LocalPath.StartsWith("\\")) {
                throw "Unsupported release base URL '$candidate': UNC/network file:// URLs are not allowed."
            }
            return $trimmed
        }
        "https" {
            if ([string]::IsNullOrWhiteSpace($parsed.Host)) {
                throw "Invalid release base URL '$candidate': missing host."
            }
            return $trimmed
        }
        "http" {
            if ($trimmed -cnotmatch '\Ahttp://(127\.0\.0\.1|localhost):([1-9][0-9]{0,4})(/.*)?\z') {
                throw "Unsupported release base URL '$candidate': plain http:// requires 127.0.0.1 or localhost with an explicit port."
            }
            $portNum = [int]$Matches[2]
            if ($portNum -lt 1 -or $portNum -gt 65535) {
                throw "Invalid release base URL '$candidate': port out of range."
            }
            if ($parsed.Host -cne "127.0.0.1" -and $parsed.Host -cne "localhost") {
                throw "Unsupported release base URL '$candidate': host mismatch."
            }
            return $trimmed
        }
        default {
            throw "Unsupported release base URL '$candidate': only https://, file:///, http://127.0.0.1:<port> and http://localhost:<port> are allowed."
        }
    }
}

function Resolve-ValidatedRedirectUri {
    param(
        [Parameter(Mandatory = $true)][System.Uri]$CurrentUri,
        [Parameter(Mandatory = $true)][string]$LocationHeader,
        [Parameter(Mandatory = $true)][bool]$RequireHttps
    )
    if ([string]::IsNullOrWhiteSpace($LocationHeader) -or $LocationHeader -match '[\r\n\t]') {
        throw "Refusing redirect with empty or invalid Location header."
    }
    $trimmedLocation = $LocationHeader.Trim()
    $targetUri = $null
    if (-not [System.Uri]::TryCreate($CurrentUri, $trimmedLocation, [ref]$targetUri)) {
        throw "Refusing redirect to unparseable Location '$LocationHeader'."
    }
    if (-not [string]::IsNullOrEmpty($targetUri.UserInfo) -or $targetUri.OriginalString -match '\Ahttps?://[^/]*@') {
        throw "Refusing redirect containing userinfo: '$($targetUri.AbsoluteUri)'."
    }
    $mustUseHttps = $RequireHttps -or [string]::Equals($CurrentUri.Scheme, "https", [System.StringComparison]::OrdinalIgnoreCase)
    $scheme = $targetUri.Scheme.ToLowerInvariant()
    if ($mustUseHttps) {
        if ($scheme -cne "https") {
            throw "Refusing insecure redirect from HTTPS to '${scheme}://'."
        }
        if ([string]::IsNullOrWhiteSpace($targetUri.Host)) {
            throw "Refusing redirect with missing host."
        }
        return $targetUri
    }
    if ($scheme -ceq "https") {
        if ([string]::IsNullOrWhiteSpace($targetUri.Host)) {
            throw "Refusing redirect with missing host."
        }
        return $targetUri
    }
    if ($scheme -ceq "http") {
        if ($targetUri.Host -cne "127.0.0.1" -and $targetUri.Host -cne "localhost") {
            throw "Refusing redirect from localhost HTTP to external host '$($targetUri.Host)'."
        }
        $authoritySource = $CurrentUri.OriginalString
        $authorityPattern = '\Ahttp://(127\.0\.0\.1|localhost):([1-9][0-9]{0,4})(/|\?|#|\z)'
        if ($trimmedLocation -cmatch '\Ahttp://') {
            $authoritySource = $trimmedLocation
        }
        elseif ($trimmedLocation -cmatch '\A//') {
            $authoritySource = $trimmedLocation
            $authorityPattern = '\A//(127\.0\.0\.1|localhost):([1-9][0-9]{0,4})(/|\?|#|\z)'
        }
        if ($authoritySource -cnotmatch $authorityPattern) {
            throw "Refusing redirect to localhost HTTP without an explicit valid port."
        }
        $explicitPort = [int]$Matches[2]
        if ($explicitPort -lt 1 -or $explicitPort -gt 65535 -or $targetUri.Port -ne $explicitPort) {
            throw "Refusing redirect to localhost HTTP without an explicit valid port."
        }
        if ($explicitPort -eq 80) {
            return [System.Uri]("http://$($targetUri.Host):80$($targetUri.PathAndQuery)")
        }
        return $targetUri
    }
    throw "Refusing redirect to unsupported scheme '${scheme}://'."
}

function Get-ReleaseFile {
    param(
        [Parameter(Mandatory = $true)][string]$Uri,
        [Parameter(Mandatory = $true)][string]$Destination
    )
    if ($Uri -match '\Afile:///') {
        $parsedUri = [System.Uri]$Uri
        if ($parsedUri.IsUnc -or -not [string]::IsNullOrEmpty($parsedUri.Host)) {
            throw "Refusing to copy from UNC/network URI '$Uri'."
        }
        $localPath = $parsedUri.LocalPath
        if (-not (Test-Path -LiteralPath $localPath -PathType Leaf)) {
            throw "Release asset not found at '$Uri'."
        }
        [System.IO.File]::Copy($localPath, $Destination, $true)
    }
    elseif ($Uri -match '\Ahttps://' -or $Uri -match '\Ahttp://(127\.0\.0\.1|localhost):[1-9][0-9]{0,4}/') {
        Add-Type -AssemblyName System.Net.Http
        $requireHttps = $Uri -match '\Ahttps://'
        if ($requireHttps) {
            [Net.ServicePointManager]::SecurityProtocol = (
                [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            )
        }

        $handler = [System.Net.Http.HttpClientHandler]::new()
        $handler.AllowAutoRedirect = $false
        $client = [System.Net.Http.HttpClient]::new($handler)
        try {
            $currentUri = [System.Uri]$Uri
            $maxRedirects = 5
            $downloaded = $false
            for ($hop = 0; $hop -le $maxRedirects; $hop++) {
                $response = $client.GetAsync($currentUri, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
                try {
                    $statusCode = [int]$response.StatusCode
                    if ($statusCode -in 301, 302, 303, 307, 308) {
                        if ($hop -eq $maxRedirects) {
                            throw "Too many redirects (more than $maxRedirects) whilst downloading '$Uri'."
                        }
                        if ($null -eq $response.Headers.Location) {
                            throw "Redirect ($statusCode) missing Location header whilst downloading '$Uri'."
                        }
                        $currentUri = Resolve-ValidatedRedirectUri `
                            -CurrentUri $currentUri `
                            -LocationHeader $response.Headers.Location.OriginalString `
                            -RequireHttps $requireHttps
                        if ([string]::Equals($currentUri.Scheme, "https", [System.StringComparison]::OrdinalIgnoreCase)) {
                            $requireHttps = $true
                            [Net.ServicePointManager]::SecurityProtocol = (
                                [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
                            )
                        }
                        continue
                    }
                    if (-not $response.IsSuccessStatusCode) {
                        throw "Failed to download '$Uri': HTTP $statusCode ($($response.ReasonPhrase))."
                    }
                    $inStream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
                    try {
                        $outStream = [System.IO.File]::Create($Destination)
                        try {
                            $inStream.CopyTo($outStream)
                        }
                        finally {
                            $outStream.Dispose()
                        }
                    }
                    finally {
                        $inStream.Dispose()
                    }
                    $downloaded = $true
                    break
                }
                finally {
                    $response.Dispose()
                }
            }
            if (-not $downloaded) {
                throw "Download did not complete for '$Uri'."
            }
        }
        finally {
            $client.Dispose()
            $handler.Dispose()
        }
    }
    else {
        throw "Refusing to download from unsupported URI '$Uri'."
    }

    if (-not (Test-Path -LiteralPath $Destination -PathType Leaf) -or (Get-Item -LiteralPath $Destination).Length -eq 0) {
        throw "Downloaded file is missing or empty: '$Uri'."
    }
}

function Assert-Sha256SumsMatch {
    param(
        [Parameter(Mandatory = $true)][string]$SumsPath,
        [Parameter(Mandatory = $true)][string]$ArchivePath,
        [Parameter(Mandatory = $true)][string]$ExpectedArchiveName
    )
    $content = [System.IO.File]::ReadAllText($SumsPath, [System.Text.Encoding]::UTF8)
    $lines = $content -split "`r`n|`n|`r"

    $matchCount = 0
    $expectedHash = ""

    foreach ($line in $lines) {
        if ($line.Length -eq 0) {
            continue
        }
        if ($line -cnotmatch '\A([0-9a-fA-F]{64}) [ \*](.+)\z') {
            throw "Malformed SHA256SUMS entry."
        }
        $hash = $Matches[1].ToLowerInvariant()
        $entryName = $Matches[2]
        if ([string]::Equals($entryName, $ExpectedArchiveName, [System.StringComparison]::Ordinal)) {
            $matchCount++
            $expectedHash = $hash
        }
    }

    if ($matchCount -eq 0) {
        throw "Archive '$ExpectedArchiveName' was not found in SHA256SUMS."
    }
    if ($matchCount -ne 1) {
        throw "Archive '$ExpectedArchiveName' appears $matchCount times in SHA256SUMS; refusing ambiguous manifest."
    }

    $actualHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $ArchivePath).Hash.ToLowerInvariant()
    if (-not [string]::Equals($actualHash, $expectedHash, [System.StringComparison]::Ordinal)) {
        throw "SHA-256 mismatch for '$ExpectedArchiveName': expected $expectedHash, got $actualHash."
    }
}

function Invoke-AttestationVerification {
    param(
        [Parameter(Mandatory = $true)][string[]]$Paths,
        [Parameter(Mandatory = $true)][string]$ResolvedVersion,
        [string]$PinSourceDigest,
        [string]$PinSignerDigest
    )
    $ghCmd = Get-Command gh -ErrorAction SilentlyContinue
    if ($null -eq $ghCmd) {
        throw "-VerifyAttestation requires the GitHub CLI (gh)."
    }

    $tag = "$($script:TagPrefix)/v$ResolvedVersion"
    foreach ($targetFile in $Paths) {
        $ghArgs = @(
            "attestation", "verify", $targetFile,
            "--repo", $script:Repo,
            "--source-ref", "refs/tags/$tag",
            "--signer-workflow", $script:SignerWorkflow
        )
        if (-not [string]::IsNullOrEmpty($PinSourceDigest)) {
            $ghArgs += @("--source-digest", $PinSourceDigest.ToLowerInvariant())
        }
        if (-not [string]::IsNullOrEmpty($PinSignerDigest)) {
            $ghArgs += @("--signer-digest", $PinSignerDigest.ToLowerInvariant())
        }
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & $ghCmd.Source @ghArgs
            $ghExit = $LASTEXITCODE
        }
        finally {
            $ErrorActionPreference = $prevEap
        }
        if ($ghExit -ne 0) {
            throw "GitHub attestation verification failed for '$([System.IO.Path]::GetFileName($targetFile))'."
        }
    }
}

function Expand-VerifiedArchive {
    param(
        [Parameter(Mandatory = $true)][string]$ArchivePath,
        [Parameter(Mandatory = $true)][string]$ExtractDir
    )
    Add-Type -AssemblyName System.IO.Compression.FileSystem

    $allowedNames = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    foreach ($allowed in @($script:BinaryName, "LICENSE", "NOTICE", "README.md")) {
        [void]$allowedNames.Add($allowed)
    }

    $seenNames = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    $binaryEntry = $null

    $archive = [System.IO.Compression.ZipFile]::OpenRead($ArchivePath)
    try {
        if ($archive.Entries.Count -eq 0) {
            throw "Archive contains no entries."
        }

        foreach ($entry in $archive.Entries) {
            $name = $entry.FullName
            if ([string]::IsNullOrEmpty($name) -or
                $name.StartsWith("/") -or
                $name.StartsWith("\") -or
                $name.EndsWith("/") -or
                $name.Contains("\") -or
                $name -match '^[A-Za-z]:' -or
                $name -match '(^|/)\.\.(/|$)') {
                throw "Unsafe archive member path rejected: '$name'."
            }

            $unixType = ($entry.ExternalAttributes -shr 16) -band 0xF000
            if ($unixType -eq 0xA000 -or ($unixType -ne 0 -and $unixType -ne 0x8000)) {
                throw "Non-regular archive member rejected (symlink or special mode): '$name'."
            }
            $winAttr = $entry.ExternalAttributes -band 0xFFFF
            if (($winAttr -band 0x0400) -ne 0 -or ($winAttr -band 0x0010) -ne 0) {
                throw "Non-regular archive member rejected (reparse point or directory): '$name'."
            }

            if (-not $allowedNames.Contains($name)) {
                throw "Unexpected archive member rejected: '$name'."
            }
            if (-not $seenNames.Add($name)) {
                throw "Duplicate archive member rejected: '$name'."
            }
            if ([string]::Equals($name, $script:BinaryName, [System.StringComparison]::Ordinal)) {
                $binaryEntry = $entry
            }
        }

        if ($null -eq $binaryEntry) {
            throw "Archive does not contain '$($script:BinaryName)'."
        }

        [void][System.IO.Directory]::CreateDirectory($ExtractDir)
        $extractRoot = [System.IO.Path]::GetFullPath($ExtractDir)
        $destPath = [System.IO.Path]::GetFullPath((Join-Path $extractRoot $script:BinaryName))
        if (-not $destPath.StartsWith($extractRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "Resolved extraction path escapes temporary directory."
        }

        $inputStream = $binaryEntry.Open()
        try {
            $outputStream = [System.IO.File]::Create($destPath)
            try {
                $inputStream.CopyTo($outputStream)
            }
            finally {
                $outputStream.Dispose()
            }
        }
        finally {
            $inputStream.Dispose()
        }

        return $destPath
    }
    finally {
        $archive.Dispose()
    }
}

function Assert-BinaryVersion {
    param(
        [Parameter(Mandatory = $true)][string]$BinaryPath,
        [Parameter(Mandatory = $true)][string]$ExpectedVersion
    )
    $expectedLine = "$($script:BinaryIdentity) $ExpectedVersion"
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $output = & $BinaryPath --version 2>&1
        $exitCode = $LASTEXITCODE
    }
    finally {
        $ErrorActionPreference = $prevEap
    }
    if ($exitCode -ne 0) {
        throw "Installed binary verification failed ('$BinaryPath --version' exited $exitCode)."
    }
    $actualLine = (($output | ForEach-Object { $_.ToString() }) -join "`n").Trim()
    if (-not [string]::Equals($actualLine, $expectedLine, [System.StringComparison]::Ordinal)) {
        throw "Installed binary identity mismatch: expected '$expectedLine', got '$actualLine'."
    }
}

function Resolve-SafeInstallDir {
    param(
        [Parameter(Mandatory = $true)][string]$RawInstallDir
    )
    if ($RawInstallDir -match '[\r\n]' -or
        $RawInstallDir.StartsWith("-") -or
        $RawInstallDir -match '\A[\\/]{2}') {
        throw "Invalid -InstallDir '$RawInstallDir': UNC paths, leading '-' and newlines are not permitted."
    }

    $provider = $null
    $drive = $null
    $resolved = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($RawInstallDir, [ref]$provider, [ref]$drive)
    [void]$drive
    if ($null -eq $provider -or $provider.Name -cne "FileSystem") {
        throw "Invalid -InstallDir '$RawInstallDir': destination must be a local FileSystem path."
    }
    if ([string]::IsNullOrWhiteSpace($resolved) -or $resolved -match '\A[\\/]{2}') {
        throw "Invalid -InstallDir '$RawInstallDir': UNC destinations are not permitted."
    }
    return [System.IO.Path]::GetFullPath($resolved)
}

function Invoke-SafeBinarySwap {
    param(
        [Parameter(Mandatory = $true)][string]$StagePath,
        [Parameter(Mandatory = $true)][string]$DestinationPath,
        [Parameter(Mandatory = $true)][string]$BackupPath,
        [scriptblock]$ReplaceAction
    )
    if ($null -eq $ReplaceAction) {
        $ReplaceAction = {
            param($src, $dst, $bak)
            [System.IO.File]::Replace($src, $dst, $bak)
        }
    }
    try {
        & $ReplaceAction $StagePath $DestinationPath $BackupPath
    }
    catch {
        $detail = $_.Exception.Message
        $backupExists = Test-Path -LiteralPath $BackupPath -PathType Leaf
        $destExists = Test-Path -LiteralPath $DestinationPath -PathType Leaf
        if ($backupExists -and -not $destExists) {
            try {
                [System.IO.File]::Move($BackupPath, $DestinationPath)
            }
            catch {
                $restoreDetail = $_.Exception.Message
                throw "Could not replace '$DestinationPath' and automatic restore failed. Your original binary is retained at '$BackupPath'; move it back to '$DestinationPath' manually. Replace error: $detail. Restore error: $restoreDetail"
            }
            throw "Could not replace '$DestinationPath'; original binary was restored from backup. Detail: $detail"
        }
        throw "Could not replace '$DestinationPath' (the executable may be in use by a running process). Close running close-control processes and re-run install.ps1; existing binary was preserved. Detail: $detail"
    }
}

function Install-CloseControl {
    param(
        [Parameter(Mandatory = $true)][string]$ResolvedVersion,
        [string]$ResolvedInstallDir,
        [bool]$InstallDirExplicit = $false,
        [switch]$DoVerifyAttestation,
        [string]$PinSourceDigest,
        [bool]$SourceDigestExplicit = $false,
        [string]$PinSignerDigest,
        [bool]$SignerDigestExplicit = $false,
        [string]$OverrideBaseUrl,
        [scriptblock]$ReplaceAction
    )

    Assert-StrictVersion -Value $ResolvedVersion
    if ($SourceDigestExplicit -or -not [string]::IsNullOrEmpty($PinSourceDigest)) {
        if ([string]::IsNullOrWhiteSpace($PinSourceDigest)) {
            throw "-SourceDigest must not be empty."
        }
        Assert-HexDigest -Label "-SourceDigest" -Value $PinSourceDigest -Length 40
    }
    if ($SignerDigestExplicit -or -not [string]::IsNullOrEmpty($PinSignerDigest)) {
        if ([string]::IsNullOrWhiteSpace($PinSignerDigest)) {
            throw "-SignerDigest must not be empty."
        }
        Assert-HexDigest -Label "-SignerDigest" -Value $PinSignerDigest -Length 40
    }

    $runningOnWindows = $true
    if (Get-Variable -Name IsWindows -ErrorAction SilentlyContinue) {
        $runningOnWindows = [bool]$IsWindows
    }
    $arch = Get-HostWindowsArchitecture
    $target = Resolve-CloseControlTarget -RunningOnWindows $runningOnWindows -Architecture $arch

    if ($InstallDirExplicit) {
        if ([string]::IsNullOrWhiteSpace($ResolvedInstallDir)) {
            throw "-InstallDir must not be empty."
        }
    }
    elseif ([string]::IsNullOrWhiteSpace($ResolvedInstallDir)) {
        if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
            throw "LOCALAPPDATA is not set; pass -InstallDir <DIR>."
        }
        $ResolvedInstallDir = Join-Path (Join-Path (Join-Path $env:LOCALAPPDATA "Programs") "close-control") "bin"
    }

    $destDir = Resolve-SafeInstallDir -RawInstallDir $ResolvedInstallDir

    $baseUrl = Resolve-ReleaseBaseUrl -ResolvedVersion $ResolvedVersion -OverrideUrl $OverrideBaseUrl
    $archiveName = "$($script:AssetStem)-$ResolvedVersion-$target.zip"

    $tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("close-control-install-" + [Guid]::NewGuid().ToString("N"))
    $stagePath = $null
    $backupPath = $null
    $swapSucceeded = $false

    try {
        [void][System.IO.Directory]::CreateDirectory($tempDir)
        $sumsPath = Join-Path $tempDir "SHA256SUMS"
        $archivePath = Join-Path $tempDir $archiveName
        $extractDir = Join-Path $tempDir "extract"

        Get-ReleaseFile -Uri "$baseUrl/SHA256SUMS" -Destination $sumsPath
        Get-ReleaseFile -Uri "$baseUrl/$archiveName" -Destination $archivePath

        Assert-Sha256SumsMatch -SumsPath $sumsPath -ArchivePath $archivePath -ExpectedArchiveName $archiveName

        if ($DoVerifyAttestation) {
            Invoke-AttestationVerification `
                -Paths @($sumsPath, $archivePath) `
                -ResolvedVersion $ResolvedVersion `
                -PinSourceDigest $PinSourceDigest `
                -PinSignerDigest $PinSignerDigest
        }

        $extractedBin = Expand-VerifiedArchive -ArchivePath $archivePath -ExtractDir $extractDir

        [void][System.IO.Directory]::CreateDirectory($destDir)
        $destBin = Join-Path $destDir $script:BinaryName
        if (Test-Path -LiteralPath $destBin -PathType Container) {
            throw "Install destination '$destBin' is a directory; refusing to overwrite."
        }
        $nonce = [Guid]::NewGuid().ToString("N")
        $stagePath = Join-Path $destDir ".close-control.tmp.$nonce.exe"
        $backupPath = Join-Path $destDir ".close-control.bak.$nonce.exe"

        [System.IO.File]::Copy($extractedBin, $stagePath, $true)
        Assert-BinaryVersion -BinaryPath $stagePath -ExpectedVersion $ResolvedVersion

        if (Test-Path -LiteralPath $destBin -PathType Leaf) {
            try {
                # Refuse replacement whilst another process holds the existing executable
                # open or mapped, avoiding orphaned backup files on Windows.
                $probeStream = [System.IO.File]::Open(
                    $destBin,
                    [System.IO.FileMode]::Open,
                    [System.IO.FileAccess]::ReadWrite,
                    [System.IO.FileShare]::None
                )
                $probeStream.Dispose()
            }
            catch {
                throw "Could not replace '$destBin' (the executable may be in use by a running process). Close running close-control processes and re-run install.ps1; existing binary was preserved. Detail: $($_.Exception.Message)"
            }
            Invoke-SafeBinarySwap -StagePath $stagePath -DestinationPath $destBin -BackupPath $backupPath -ReplaceAction $ReplaceAction
            $stagePath = $null
            $swapSucceeded = $true
        }
        else {
            [System.IO.File]::Move($stagePath, $destBin)
            $stagePath = $null
            $swapSucceeded = $true
        }

        Assert-BinaryVersion -BinaryPath $destBin -ExpectedVersion $ResolvedVersion

        Write-Output "Installed $($script:BinaryIdentity) $ResolvedVersion to $destBin"

        $pathEntries = @()
        if ($env:PATH) {
            $pathEntries = $env:PATH -split ';' | ForEach-Object { $_.TrimEnd('\') }
        }
        if ($pathEntries -notcontains $destDir.TrimEnd('\')) {
            Write-Output "Note: $destDir is not on your PATH. Add it to your user PATH to run close-control directly."
        }
    }
    finally {
        if ($null -ne $stagePath -and (Test-Path -LiteralPath $stagePath)) {
            Remove-Item -LiteralPath $stagePath -Force -ErrorAction SilentlyContinue
        }
        if ($swapSucceeded -and $null -ne $backupPath -and (Test-Path -LiteralPath $backupPath)) {
            Remove-Item -LiteralPath $backupPath -Force -ErrorAction SilentlyContinue
        }
        if (Test-Path -LiteralPath $tempDir) {
            Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

if ($MyInvocation.InvocationName -ne '.') {
    Install-CloseControl `
        -ResolvedVersion $Version `
        -ResolvedInstallDir $InstallDir `
        -InstallDirExplicit $PSBoundParameters.ContainsKey('InstallDir') `
        -DoVerifyAttestation:$VerifyAttestation `
        -PinSourceDigest $SourceDigest `
        -SourceDigestExplicit $PSBoundParameters.ContainsKey('SourceDigest') `
        -PinSignerDigest $SignerDigest `
        -SignerDigestExplicit $PSBoundParameters.ContainsKey('SignerDigest') `
        -OverrideBaseUrl $ReleaseBaseUrl
}
