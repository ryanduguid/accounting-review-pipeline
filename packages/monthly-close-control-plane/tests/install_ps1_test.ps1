# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.

# Deterministic offline test suite for packages/monthly-close-control-plane/install.ps1.
# Fabricates local release ZIP archives and tiny native stub executables; makes zero network calls.

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
if (Get-Variable -Name PSNativeCommandUseErrorActionPreference -ErrorAction SilentlyContinue) {
    $PSNativeCommandUseErrorActionPreference = $false
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$PkgDir = Split-Path -Parent $PSScriptRoot
$Installer = Join-Path $PkgDir "install.ps1"
$VersionFile = Join-Path $PkgDir "VERSION"
$PinnedVersion = (Get-Content -LiteralPath $VersionFile -Raw).Trim()

$CurrentShellExe = (Get-Process -Id $PID).Path
$CscExe = Join-Path $env:SystemRoot "Microsoft.NET\Framework64\v4.0.30319\csc.exe"
if (-not (Test-Path -LiteralPath $CscExe -PathType Leaf)) {
    $CscExe = Join-Path $env:SystemRoot "Microsoft.NET\Framework\v4.0.30319\csc.exe"
}
if (-not (Test-Path -LiteralPath $CscExe -PathType Leaf)) {
    throw "csc.exe is required to compile tiny local fixture executables for install.ps1 tests."
}

$WorkRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("mccp-install-ps1-test-" + [Guid]::NewGuid().ToString("N"))
[void][System.IO.Directory]::CreateDirectory($WorkRoot)

$script:PassCount = 0

function Write-Pass {
    param([string]$Message)
    $script:PassCount++
    Write-Output "PASS: $Message"
}

function Assert-True {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) {
        throw "ASSERTION FAILED: $Message"
    }
}

function Assert-Substring {
    param([string]$Text, [string]$Expected, [string]$Context)
    if ($Text -notlike "*$Expected*") {
        throw "ASSERTION FAILED ($Context): expected output to contain '$Expected', got:`n$Text"
    }
}

function Write-StubExe {
    param(
        [Parameter(Mandatory = $true)][string]$OutputExe,
        [Parameter(Mandatory = $true)][string]$VersionLine
    )
    $srcPath = $OutputExe + ".cs"
    $escaped = $VersionLine.Replace('\', '\\').Replace('"', '\"')
    $code = @"
using System;
using System.Threading;
class StubCloseControl {
    static int Main(string[] args) {
        if (args.Length == 1 && args[0] == "--hold") {
            Thread.Sleep(60000);
            return 0;
        }
        if (args.Length == 1 && args[0] == "--version") {
            Console.WriteLine("$escaped");
            return 0;
        }
        return 1;
    }
}
"@
    [System.IO.File]::WriteAllText($srcPath, $code, [System.Text.Encoding]::UTF8)
    $cscOut = & $CscExe /nologo /target:exe /out:$OutputExe $srcPath 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "csc.exe failed building stub exe: $cscOut"
    }
    Remove-Item -LiteralPath $srcPath -Force
}

function Write-FakeGhExe {
    param(
        [Parameter(Mandatory = $true)][string]$OutputExe
    )
    $srcPath = $OutputExe + ".cs"
    $code = @"
using System;
using System.IO;
class FakeGh {
    static int Main(string[] args) {
        var joined = string.Join(" ", args);
        var logFile = Environment.GetEnvironmentVariable("FAKE_GH_LOG");
        if (!string.IsNullOrEmpty(logFile)) {
            File.AppendAllText(logFile, joined + Environment.NewLine);
        }
        var failSubstr = Environment.GetEnvironmentVariable("FAKE_GH_FAIL_SUBSTR");
        if (!string.IsNullOrEmpty(failSubstr) && joined.IndexOf(failSubstr, StringComparison.Ordinal) >= 0) {
            return 1;
        }
        var codeStr = Environment.GetEnvironmentVariable("FAKE_GH_EXIT");
        int code = 0;
        if (!string.IsNullOrEmpty(codeStr)) { int.TryParse(codeStr, out code); }
        return code;
    }
}
"@
    [System.IO.File]::WriteAllText($srcPath, $code, [System.Text.Encoding]::UTF8)
    $cscOut = & $CscExe /nologo /target:exe /out:$OutputExe $srcPath 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "csc.exe failed building fake gh.exe: $cscOut"
    }
    Remove-Item -LiteralPath $srcPath -Force
}

function Write-LoopbackRedirectServerExe {
    param(
        [Parameter(Mandatory = $true)][string]$OutputExe
    )
    $srcPath = $OutputExe + ".cs"
    $code = @"
using System;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;

class LoopbackServer {
    static void WriteResponse(NetworkStream stream, string status, string headers, byte[] body) {
        var head = Encoding.ASCII.GetBytes("HTTP/1.1 " + status + "\r\nContent-Length: " + body.Length + "\r\nConnection: close\r\n" + headers + "\r\n");
        stream.Write(head, 0, head.Length);
        if (body.Length > 0) { stream.Write(body, 0, body.Length); }
        stream.Flush();
    }

    static int Main(string[] args) {
        var rootDir = args[0];
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        var port = ((IPEndPoint)listener.LocalEndpoint).Port;
        Console.WriteLine(port);
        Console.Out.Flush();
        while (true) {
            using (var client = listener.AcceptTcpClient())
            using (var stream = client.GetStream())
            using (var reader = new StreamReader(stream, Encoding.ASCII, false, 1024, true)) {
                var reqLine = reader.ReadLine();
                if (string.IsNullOrEmpty(reqLine)) { continue; }
                string line;
                while (!string.IsNullOrEmpty(line = reader.ReadLine())) { }
                var parts = reqLine.Split(' ');
                var path = parts.Length > 1 ? parts[1] : "/";
                if (path.StartsWith("/evil-redirect/", StringComparison.Ordinal)) {
                    WriteResponse(stream, "302 Found", "Location: http://evil.example/payload\r\n", new byte[0]);
                } else if (path.StartsWith("/loop/", StringComparison.Ordinal)) {
                    WriteResponse(stream, "302 Found", "Location: /loop/next\r\n", new byte[0]);
                } else if (path.StartsWith("/redir/", StringComparison.Ordinal)) {
                    var leaf = path.Substring("/redir/".Length);
                    WriteResponse(stream, "302 Found", "Location: /real/" + leaf + "\r\n", new byte[0]);
                } else if (path.StartsWith("/real/", StringComparison.Ordinal)) {
                    var leaf = Path.GetFileName(path.Substring("/real/".Length));
                    var filePath = Path.Combine(rootDir, leaf);
                    if (File.Exists(filePath)) {
                        WriteResponse(stream, "200 OK", "Content-Type: application/octet-stream\r\n", File.ReadAllBytes(filePath));
                    } else {
                        WriteResponse(stream, "404 Not Found", "", Encoding.ASCII.GetBytes("missing"));
                    }
                } else {
                    WriteResponse(stream, "404 Not Found", "", Encoding.ASCII.GetBytes("missing"));
                }
            }
        }
    }
}
"@
    [System.IO.File]::WriteAllText($srcPath, $code, [System.Text.Encoding]::UTF8)
    $cscOut = & $CscExe /nologo /target:exe /out:$OutputExe $srcPath 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "csc.exe failed building loopback server exe: $cscOut"
    }
    Remove-Item -LiteralPath $srcPath -Force
}

function Add-ZipTextEntry {
    param(
        [System.IO.Compression.ZipArchive]$Archive,
        [string]$EntryName,
        [string]$Text,
        [int]$ExternalAttributes = -2119958528 # 0x81A40000 (regular file 0644)
    )
    $entry = $Archive.CreateEntry($EntryName)
    $entry.ExternalAttributes = $ExternalAttributes
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($Text)
    $stream = $entry.Open()
    try { $stream.Write($bytes, 0, $bytes.Length) }
    finally { $stream.Dispose() }
}

function Add-ZipFileEntry {
    param(
        [System.IO.Compression.ZipArchive]$Archive,
        [string]$EntryName,
        [string]$SourceFile,
        [int]$ExternalAttributes = -2115174400 # 0x81ED0000 (regular file 0755)
    )
    $entry = $Archive.CreateEntry($EntryName)
    $entry.ExternalAttributes = $ExternalAttributes
    $bytes = [System.IO.File]::ReadAllBytes($SourceFile)
    $stream = $entry.Open()
    try { $stream.Write($bytes, 0, $bytes.Length) }
    finally { $stream.Dispose() }
}

function Write-ZipFixture {
    param(
        [Parameter(Mandatory = $true)][string]$ZipPath,
        [Parameter(Mandatory = $true)][string]$StubExePath,
        [string]$Mode = "valid"
    )
    if (Test-Path -LiteralPath $ZipPath) {
        Remove-Item -LiteralPath $ZipPath -Force
    }
    $fs = [System.IO.File]::Create($ZipPath)
    try {
        $zip = [System.IO.Compression.ZipArchive]::new($fs, [System.IO.Compression.ZipArchiveMode]::Create)
        try {
            if ($Mode -ne "missing-bin" -and $Mode -ne "symlink") {
                Add-ZipFileEntry -Archive $zip -EntryName "close-control.exe" -SourceFile $StubExePath
            }
            Add-ZipTextEntry -Archive $zip -EntryName "LICENSE" -Text "AGPL-3.0-or-later`n"
            Add-ZipTextEntry -Archive $zip -EntryName "NOTICE" -Text "Copyright 2026 Ryan Duguid`n"
            Add-ZipTextEntry -Archive $zip -EntryName "README.md" -Text "# Monthly Close Controls`n"

            switch ($Mode) {
                "traversal-slash" { Add-ZipTextEntry -Archive $zip -EntryName "../escape.txt" -Text "escape" }
                "traversal-backslash" { Add-ZipTextEntry -Archive $zip -EntryName "..\escape.txt" -Text "escape" }
                "absolute" { Add-ZipTextEntry -Archive $zip -EntryName "/etc/evil" -Text "escape" }
                "drive" { Add-ZipTextEntry -Archive $zip -EntryName "C:/evil.exe" -Text "escape" }
                "symlink" {
                    # 0xA1FF0000 as signed Int32 = -1577123840 (Unix S_IFLNK)
                    Add-ZipTextEntry -Archive $zip -EntryName "close-control.exe" -Text "target" -ExternalAttributes -1577123840
                }
                "reparse" {
                    # Windows FILE_ATTRIBUTE_REPARSE_POINT (0x0400)
                    Add-ZipTextEntry -Archive $zip -EntryName "README.md" -Text "reparse" -ExternalAttributes 0x0400
                }
                "dup-member" { Add-ZipTextEntry -Archive $zip -EntryName "LICENSE" -Text "duplicate`n" }
                "dir-entry" { [void]$zip.CreateEntry("subdir/") }
                "extra" { Add-ZipTextEntry -Archive $zip -EntryName "unexpected.txt" -Text "surprise" }
                "valid" { }
                { $_ -in @("licence-files", "dup-licence-file") } {
                    foreach ($name in @("Python-LICENSE.txt", "Rust-COPYRIGHT-library.html", "THIRD-PARTY-LICENSES.txt", "Unicode-LICENSE.txt")) {
                        Add-ZipTextEntry -Archive $zip -EntryName $name -Text "licence`n"
                    }
                    if ($Mode -eq "dup-licence-file") {
                        Add-ZipTextEntry -Archive $zip -EntryName "THIRD-PARTY-LICENSES.txt" -Text "duplicate`n"
                    }
                }
                "missing-bin" { }
                default { throw "Unknown fixture mode: $Mode" }
            }
        }
        finally {
            $zip.Dispose()
        }
    }
    finally {
        $fs.Dispose()
    }
}

function Write-Sha256Manifest {
    param(
        [Parameter(Mandatory = $true)][string]$SumsPath,
        [Parameter(Mandatory = $true)][string]$ArchiveName,
        [Parameter(Mandatory = $true)][string]$Digest,
        [string]$Style = "crlf"
    )
    $other = "0" * 64
    switch ($Style) {
        "crlf" {
            # A release also lists its MCP Bundle, which the installer must pass over.
            $text = "$other  monthly-close-control-plane-1.6.1.zip`r`n$Digest  $ArchiveName`r`n$other  monthly-close-control-plane.mcpb`r`n"
        }
        "lf-star" {
            $text = "$other *monthly-close-control-plane-1.6.1.zip`n$Digest *$ArchiveName`n"
        }
        "duplicate" {
            $text = "$Digest  $ArchiveName`r`n$Digest  $ArchiveName`r`n"
        }
        "missing" {
            $text = "$other  monthly-close-control-plane-1.6.1.zip`r`n"
        }
        "malformed" {
            $text = "not-a-valid-hash  $ArchiveName`r`n"
        }
        default { throw "Unknown sums style: $Style" }
    }
    [System.IO.File]::WriteAllBytes($SumsPath, [System.Text.Encoding]::UTF8.GetBytes($text))
}

function Invoke-InstallerProcess {
    param(
        [string[]]$InstallerArgs,
        [string]$IsolatedTempDir,
        [hashtable]$ExtraEnv = @{}
    )
    [void][System.IO.Directory]::CreateDirectory($IsolatedTempDir)
    $savedEnv = @{}
    $toSet = @{
        TEMP = $IsolatedTempDir
        TMP  = $IsolatedTempDir
    }
    foreach ($k in $ExtraEnv.Keys) {
        $toSet[$k] = $ExtraEnv[$k]
    }
    foreach ($k in $toSet.Keys) {
        $savedEnv[$k] = [System.Environment]::GetEnvironmentVariable($k, "Process")
        [System.Environment]::SetEnvironmentVariable($k, $toSet[$k], "Process")
    }
    try {
        $shellArgs = @("-NoProfile", "-NonInteractive")
        if ([System.IO.Path]::GetFileNameWithoutExtension($CurrentShellExe) -ieq "powershell") {
            $shellArgs += @("-ExecutionPolicy", "Bypass")
        }
        $shellArgs += @("-File", $Installer)
        $shellArgs += $InstallerArgs

        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            $output = & $CurrentShellExe @shellArgs 2>&1
            $exitCode = $LASTEXITCODE
        }
        finally {
            $ErrorActionPreference = $prevEap
        }
        return [pscustomobject]@{
            ExitCode = $exitCode
            Output   = (($output | ForEach-Object { $_.ToString() }) -join "`n")
        }
    }
    finally {
        foreach ($k in $savedEnv.Keys) {
            [System.Environment]::SetEnvironmentVariable($k, $savedEnv[$k], "Process")
        }
    }
}

function Assert-TempDirClean {
    param([string]$TempDir, [string]$Context)
    $leftovers = @(Get-ChildItem -LiteralPath $TempDir -Force -ErrorAction SilentlyContinue)
    if ($leftovers.Count -ne 0) {
        $names = ($leftovers | ForEach-Object { $_.Name }) -join ', '
        throw "ASSERTION FAILED: $Context left temporary files behind: $names"
    }
}

function ConvertTo-FileUri {
    param([string]$DirPath)
    return ([System.Uri]::new((Resolve-Path -LiteralPath $DirPath).Path)).AbsoluteUri.TrimEnd('/')
}

try {
    # Dot-source install.ps1 to inspect host target and unit-test Resolve-CloseControlTarget.
    . $Installer
    $HostArch = Get-HostWindowsArchitecture
    $HostTarget = Resolve-CloseControlTarget -RunningOnWindows $true -Architecture $HostArch
    $ArchiveName = "monthly-close-control-plane-$PinnedVersion-$HostTarget.zip"

    $StubValidExe = Join-Path $WorkRoot "stub-valid.exe"
    $StubOldExe = Join-Path $WorkRoot "stub-old.exe"
    $StubWrongVerExe = Join-Path $WorkRoot "stub-wrong.exe"
    Write-StubExe -OutputExe $StubValidExe -VersionLine "close-control $PinnedVersion"
    Write-StubExe -OutputExe $StubOldExe -VersionLine "close-control 1.6.0"
    Write-StubExe -OutputExe $StubWrongVerExe -VersionLine "close-control 9.9.9"

    # 1. Default version sync against packages/monthly-close-control-plane/VERSION
    $installerText = [System.IO.File]::ReadAllText($Installer, [System.Text.Encoding]::UTF8)
    Assert-True ($installerText -cmatch '\[string\]\$Version\s*=\s*"([^"]+)"') "Could not locate default Version parameter in install.ps1"
    Assert-True ($Matches[1] -ceq $PinnedVersion) "install.ps1 default Version '$($Matches[1])' != VERSION '$PinnedVersion'"
    Write-Pass "default version matches packages/monthly-close-control-plane/VERSION ($PinnedVersion)"

    # 2. Target resolution matrix (including unsupported arch and non-Windows)
    Assert-True ((Resolve-CloseControlTarget -RunningOnWindows $true -Architecture "X64") -ceq "x86_64-pc-windows-msvc") "X64 mapping"
    Assert-True ((Resolve-CloseControlTarget -RunningOnWindows $true -Architecture "AMD64") -ceq "x86_64-pc-windows-msvc") "AMD64 mapping"
    Assert-True ((Resolve-CloseControlTarget -RunningOnWindows $true -Architecture "Arm64") -ceq "aarch64-pc-windows-msvc") "Arm64 mapping"
    foreach ($badArch in @("X86", "Arm", "S390x")) {
        $threw = $false
        try { [void](Resolve-CloseControlTarget -RunningOnWindows $true -Architecture $badArch) }
        catch { $threw = $_.Exception.Message -like "*Unsupported Windows architecture*" }
        Assert-True $threw "Expected unsupported arch error for $badArch"
    }
    $threwOs = $false
    try { [void](Resolve-CloseControlTarget -RunningOnWindows $false -Architecture "X64") }
    catch { $threwOs = $_.Exception.Message -like "*install.sh*" }
    Assert-True $threwOs "Expected non-Windows OS rejection"
    Write-Pass "target resolution accepts X64/Arm64 and fails closed on unsupported OS/arch"

    # 3. Valid install into path with spaces + CRLF SHA256SUMS + clean upgrade
    $caseDir = Join-Path $WorkRoot "valid-spaces"
    $relDir = Join-Path $caseDir "release dir with spaces"
    $destDir = Join-Path $caseDir "install dir with spaces\bin"
    $tmpDir = Join-Path $caseDir "tmp"
    [void][System.IO.Directory]::CreateDirectory($relDir)
    $zipPath = Join-Path $relDir $ArchiveName
    Write-ZipFixture -ZipPath $zipPath -StubExePath $StubValidExe -Mode "licence-files"
    $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $zipPath).Hash.ToLowerInvariant()
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $digest -Style "crlf"

    $res = Invoke-InstallerProcess -InstallerArgs @("-InstallDir", $destDir, "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir)) -IsolatedTempDir $tmpDir
    Assert-True ($res.ExitCode -eq 0) "Valid install failed (exit $($res.ExitCode)): $($res.Output)"
    Assert-Substring -Text $res.Output -Expected "Installed close-control $PinnedVersion" -Context "valid-install"
    $installedExe = Join-Path $destDir "close-control.exe"
    Assert-True (Test-Path -LiteralPath $installedExe -PathType Leaf) "Installed binary missing"
    $verOut = (& $installedExe --version).Trim()
    Assert-True ($verOut -ceq "close-control $PinnedVersion") "Unexpected installed version: $verOut"
    Assert-TempDirClean -TempDir $tmpDir -Context "valid-install"
    Write-Pass "valid install with spaces in paths and CRLF SHA256SUMS"

    # 4. LF + '*' SHA256SUMS and in-place replacement of existing binary
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $digest -Style "lf-star"
    [System.IO.File]::Copy($StubOldExe, $installedExe, $true)
    $res = Invoke-InstallerProcess -InstallerArgs @("-InstallDir", $destDir, "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir)) -IsolatedTempDir $tmpDir
    Assert-True ($res.ExitCode -eq 0) "Upgrade install failed: $($res.Output)"
    Assert-True (((& $installedExe --version).Trim()) -ceq "close-control $PinnedVersion") "Upgrade did not replace binary"
    $leftoverStage = @(Get-ChildItem -LiteralPath $destDir -Filter ".close-control.*" -Force -ErrorAction SilentlyContinue)
    Assert-True ($leftoverStage.Count -eq 0) "Upgrade left staging/backup files behind"
    Assert-TempDirClean -TempDir $tmpDir -Context "upgrade-install"
    Write-Pass "LF + '*' SHA256SUMS and clean in-place upgrade"

    # 5. Reject invalid versions (including 'latest')
    foreach ($badVer in @("latest", "v$PinnedVersion", "1.6", "01.6.1", "../1.6.1")) {
        $res = Invoke-InstallerProcess -InstallerArgs @("-Version", $badVer, "-InstallDir", (Join-Path $WorkRoot "unused")) -IsolatedTempDir (Join-Path $WorkRoot "tmp-badver")
        Assert-True ($res.ExitCode -ne 0) "Invalid version '$badVer' unexpectedly succeeded"
        Assert-Substring -Text $res.Output -Expected "Invalid version" -Context "bad-version-$badVer"
    }
    Write-Pass "rejects invalid versions including 'latest'"

    # 6. Unavailable release
    $emptyRel = Join-Path $WorkRoot "empty-rel"
    $tmpEmpty = Join-Path $WorkRoot "tmp-empty"
    [void][System.IO.Directory]::CreateDirectory($emptyRel)
    $res = Invoke-InstallerProcess -InstallerArgs @("-InstallDir", (Join-Path $WorkRoot "bin-empty"), "-ReleaseBaseUrl", (ConvertTo-FileUri $emptyRel)) -IsolatedTempDir $tmpEmpty
    Assert-True ($res.ExitCode -ne 0) "Unavailable release unexpectedly succeeded"
    Assert-Substring -Text $res.Output -Expected "not found" -Context "unavailable-release"
    Assert-TempDirClean -TempDir $tmpEmpty -Context "unavailable-release"
    Write-Pass "unavailable release fails closed and cleans up temp dir"

    # 7. Hash mismatch preserves existing binary
    $caseDir = Join-Path $WorkRoot "hash-mismatch"
    $relDir = Join-Path $caseDir "release"
    $destDir = Join-Path $caseDir "bin"
    $tmpDir = Join-Path $caseDir "tmp"
    [void][System.IO.Directory]::CreateDirectory($relDir)
    [void][System.IO.Directory]::CreateDirectory($destDir)
    $existingExe = Join-Path $destDir "close-control.exe"
    [System.IO.File]::Copy($StubOldExe, $existingExe, $true)
    Write-ZipFixture -ZipPath (Join-Path $relDir $ArchiveName) -StubExePath $StubValidExe -Mode "valid"
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest ("a" * 64) -Style "crlf"

    $res = Invoke-InstallerProcess -InstallerArgs @("-InstallDir", $destDir, "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir)) -IsolatedTempDir $tmpDir
    Assert-True ($res.ExitCode -ne 0) "Hash mismatch unexpectedly succeeded"
    Assert-Substring -Text $res.Output -Expected "SHA-256 mismatch" -Context "hash-mismatch"
    Assert-True (((& $existingExe --version).Trim()) -ceq "close-control 1.6.0") "Hash mismatch clobbered existing binary"
    Assert-TempDirClean -TempDir $tmpDir -Context "hash-mismatch"
    Write-Pass "hash mismatch fails closed and preserves existing binary"

    # 8. Duplicate, missing and malformed SHA256SUMS
    foreach ($pair in @(
            @("duplicate", "appears 2 times"),
            @("missing", "was not found"),
            @("malformed", "Malformed SHA256SUMS")
        )) {
        $style = $pair[0]
        $expectedMsg = $pair[1]
        $caseDir = Join-Path $WorkRoot "sums-$style"
        $relDir = Join-Path $caseDir "release"
        $tmpDir = Join-Path $caseDir "tmp"
        [void][System.IO.Directory]::CreateDirectory($relDir)
        $zp = Join-Path $relDir $ArchiveName
        Write-ZipFixture -ZipPath $zp -StubExePath $StubValidExe -Mode "valid"
        $dg = (Get-FileHash -Algorithm SHA256 -LiteralPath $zp).Hash.ToLowerInvariant()
        Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $dg -Style $style

        $res = Invoke-InstallerProcess -InstallerArgs @("-InstallDir", (Join-Path $caseDir "bin"), "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir)) -IsolatedTempDir $tmpDir
        Assert-True ($res.ExitCode -ne 0) "sums-$style unexpectedly succeeded"
        Assert-Substring -Text $res.Output -Expected $expectedMsg -Context "sums-$style"
        Assert-TempDirClean -TempDir $tmpDir -Context "sums-$style"
    }
    Write-Pass "rejects duplicate, missing and malformed SHA256SUMS entries"

    # 9. Corrupt ZIP archive with matching SHA256SUMS
    $caseDir = Join-Path $WorkRoot "corrupt-zip"
    $relDir = Join-Path $caseDir "release"
    $tmpDir = Join-Path $caseDir "tmp"
    [void][System.IO.Directory]::CreateDirectory($relDir)
    $corruptZip = Join-Path $relDir $ArchiveName
    [System.IO.File]::WriteAllText($corruptZip, "not a zip archive", [System.Text.Encoding]::UTF8)
    $dg = (Get-FileHash -Algorithm SHA256 -LiteralPath $corruptZip).Hash.ToLowerInvariant()
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $dg -Style "crlf"

    $res = Invoke-InstallerProcess -InstallerArgs @("-InstallDir", (Join-Path $caseDir "bin"), "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir)) -IsolatedTempDir $tmpDir
    Assert-True ($res.ExitCode -ne 0) "Corrupt ZIP unexpectedly succeeded"
    Assert-TempDirClean -TempDir $tmpDir -Context "corrupt-zip"
    Write-Pass "corrupt ZIP archive rejected"

    # 10. Malicious ZIP entries (traversal, backslash, absolute, drive, symlink, reparse, dup-member, dup-licence-file, dir-entry, extra, missing-bin)
    foreach ($mode in @("traversal-slash", "traversal-backslash", "absolute", "drive", "symlink", "reparse", "dup-member", "dup-licence-file", "dir-entry", "extra", "missing-bin")) {
        $caseDir = Join-Path $WorkRoot "malicious-$mode"
        $relDir = Join-Path $caseDir "release"
        $destDir = Join-Path $caseDir "bin"
        $tmpDir = Join-Path $caseDir "tmp"
        [void][System.IO.Directory]::CreateDirectory($relDir)
        $zp = Join-Path $relDir $ArchiveName
        Write-ZipFixture -ZipPath $zp -StubExePath $StubValidExe -Mode $mode
        $dg = (Get-FileHash -Algorithm SHA256 -LiteralPath $zp).Hash.ToLowerInvariant()
        Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $dg -Style "crlf"

        $res = Invoke-InstallerProcess -InstallerArgs @("-InstallDir", $destDir, "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir)) -IsolatedTempDir $tmpDir
        Assert-True ($res.ExitCode -ne 0) "malicious-$mode unexpectedly succeeded"
        Assert-True (-not (Test-Path -LiteralPath (Join-Path $destDir "close-control.exe"))) "malicious-$mode installed binary"
        Assert-True (-not (Test-Path -LiteralPath (Join-Path $tmpDir "escape.txt"))) "malicious-$mode escaped temp dir"
        Assert-TempDirClean -TempDir $tmpDir -Context "malicious-$mode"
    }
    Write-Pass "rejects ZIP path traversal, absolute and drive paths, symlinks, reparse points, duplicate members, directory entries, extra entries and missing binary"

    # 11. Staged version mismatch preserves existing binary
    $caseDir = Join-Path $WorkRoot "staged-version-mismatch"
    $relDir = Join-Path $caseDir "release"
    $destDir = Join-Path $caseDir "bin"
    $tmpDir = Join-Path $caseDir "tmp"
    [void][System.IO.Directory]::CreateDirectory($relDir)
    [void][System.IO.Directory]::CreateDirectory($destDir)
    $existingExe = Join-Path $destDir "close-control.exe"
    [System.IO.File]::Copy($StubOldExe, $existingExe, $true)
    $zp = Join-Path $relDir $ArchiveName
    Write-ZipFixture -ZipPath $zp -StubExePath $StubWrongVerExe -Mode "valid"
    $dg = (Get-FileHash -Algorithm SHA256 -LiteralPath $zp).Hash.ToLowerInvariant()
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $dg -Style "crlf"

    $res = Invoke-InstallerProcess -InstallerArgs @("-InstallDir", $destDir, "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir)) -IsolatedTempDir $tmpDir
    Assert-True ($res.ExitCode -ne 0) "staged-version-mismatch unexpectedly succeeded"
    Assert-Substring -Text $res.Output -Expected "identity mismatch" -Context "staged-version-mismatch"
    Assert-True (((& $existingExe --version).Trim()) -ceq "close-control 1.6.0") "staged-version-mismatch clobbered existing binary"
    $leftoverStage = @(Get-ChildItem -LiteralPath $destDir -Filter ".close-control.*" -Force -ErrorAction SilentlyContinue)
    Assert-True ($leftoverStage.Count -eq 0) "staged-version-mismatch left staging file behind"
    Assert-TempDirClean -TempDir $tmpDir -Context "staged-version-mismatch"
    Write-Pass "preserves existing binary and cleans staging file on --version mismatch"

    # 12. Locked running executable replacement fails cleanly and preserves existing binary
    $caseDir = Join-Path $WorkRoot "locked-running-exe"
    $relDir = Join-Path $caseDir "release"
    $destDir = Join-Path $caseDir "bin"
    $tmpDir = Join-Path $caseDir "tmp"
    [void][System.IO.Directory]::CreateDirectory($relDir)
    [void][System.IO.Directory]::CreateDirectory($destDir)
    $existingExe = Join-Path $destDir "close-control.exe"
    [System.IO.File]::Copy($StubOldExe, $existingExe, $true)
    $zp = Join-Path $relDir $ArchiveName
    Write-ZipFixture -ZipPath $zp -StubExePath $StubValidExe -Mode "valid"
    $dg = (Get-FileHash -Algorithm SHA256 -LiteralPath $zp).Hash.ToLowerInvariant()
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $dg -Style "crlf"

    $holder = Start-Process -FilePath $existingExe -ArgumentList "--hold" -PassThru -WindowStyle Hidden
    try {
        Start-Sleep -Milliseconds 300
        $res = Invoke-InstallerProcess -InstallerArgs @("-InstallDir", $destDir, "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir)) -IsolatedTempDir $tmpDir
        Assert-True ($res.ExitCode -ne 0) "Locked running exe replacement unexpectedly succeeded"
        Assert-Substring -Text $res.Output -Expected "existing binary was preserved" -Context "locked-exe"
    }
    finally {
        if (-not $holder.HasExited) {
            Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue
            $holder.WaitForExit(5000) | Out-Null
        }
    }
    Assert-True (((& $existingExe --version).Trim()) -ceq "close-control 1.6.0") "Locked exe test corrupted existing binary"
    $leftoverStage = @(Get-ChildItem -LiteralPath $destDir -Filter ".close-control.*" -Force -ErrorAction SilentlyContinue)
    Assert-True ($leftoverStage.Count -eq 0) "Locked exe failure left staging/backup files behind"
    Assert-TempDirClean -TempDir $tmpDir -Context "locked-exe"
    Write-Pass "running/locked executable replacement fails cleanly and preserves existing binary"

    # 13. Optional -VerifyAttestation invokes gh attestation verify and fails closed
    $caseDir = Join-Path $WorkRoot "attestation"
    $relDir = Join-Path $caseDir "release"
    $shimDir = Join-Path $caseDir "shims"
    $destDir = Join-Path $caseDir "bin"
    $tmpDir = Join-Path $caseDir "tmp"
    $logFile = Join-Path $caseDir "gh.log"
    [void][System.IO.Directory]::CreateDirectory($relDir)
    [void][System.IO.Directory]::CreateDirectory($shimDir)
    Write-FakeGhExe -OutputExe (Join-Path $shimDir "gh.exe")
    $zp = Join-Path $relDir $ArchiveName
    Write-ZipFixture -ZipPath $zp -StubExePath $StubValidExe -Mode "valid"
    $dg = (Get-FileHash -Algorithm SHA256 -LiteralPath $zp).Hash.ToLowerInvariant()
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $dg -Style "crlf"

    $srcSha = "1" * 40
    $sigSha = "2" * 40
    $extraEnv = @{
        PATH         = "$shimDir;$env:PATH"
        FAKE_GH_LOG  = $logFile
        FAKE_GH_EXIT = "0"
    }
    $res = Invoke-InstallerProcess -InstallerArgs @(
        "-InstallDir", $destDir,
        "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir),
        "-VerifyAttestation",
        "-SourceDigest", $srcSha,
        "-SignerDigest", $sigSha
    ) -IsolatedTempDir $tmpDir -ExtraEnv $extraEnv
    Assert-True ($res.ExitCode -eq 0) "Attestation pass failed: $($res.Output)"
    $ghLog = [System.IO.File]::ReadAllText($logFile, [System.Text.Encoding]::UTF8)
    Assert-Substring -Text $ghLog -Expected "attestation verify" -Context "attestation-log"
    Assert-Substring -Text $ghLog -Expected "SHA256SUMS" -Context "attestation-sums"
    Assert-Substring -Text $ghLog -Expected $ArchiveName -Context "attestation-archive"
    Assert-Substring -Text $ghLog -Expected "--source-ref refs/tags/monthly-close-control-plane/v$PinnedVersion" -Context "attestation-ref"
    Assert-Substring -Text $ghLog -Expected "--signer-workflow ryanduguid/release-policy/.github/workflows/release-binary.yml" -Context "attestation-workflow"
    Assert-Substring -Text $ghLog -Expected "--source-digest $srcSha" -Context "attestation-source"
    Assert-Substring -Text $ghLog -Expected "--signer-digest $sigSha" -Context "attestation-signer"

    $extraEnv["FAKE_GH_EXIT"] = "1"
    $res = Invoke-InstallerProcess -InstallerArgs @(
        "-InstallDir", (Join-Path $caseDir "bin-fail"),
        "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir),
        "-VerifyAttestation"
    ) -IsolatedTempDir $tmpDir -ExtraEnv $extraEnv
    Assert-True ($res.ExitCode -ne 0) "Attestation failure unexpectedly succeeded"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $caseDir "bin-fail\close-control.exe"))) "Attestation failure installed binary"
    Assert-TempDirClean -TempDir $tmpDir -Context "attestation-fail"

    # Succeed for SHA256SUMS, fail for the archive -> must fail closed and install nothing
    $archiveFailEnv = @{
        PATH                = "$shimDir;$env:PATH"
        FAKE_GH_LOG         = $logFile
        FAKE_GH_EXIT        = "0"
        FAKE_GH_FAIL_SUBSTR = $ArchiveName
    }
    $res = Invoke-InstallerProcess -InstallerArgs @(
        "-InstallDir", (Join-Path $caseDir "bin-fail-archive"),
        "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir),
        "-VerifyAttestation"
    ) -IsolatedTempDir $tmpDir -ExtraEnv $archiveFailEnv
    Assert-True ($res.ExitCode -ne 0) "Attestation archive-only failure unexpectedly succeeded"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $caseDir "bin-fail-archive\close-control.exe"))) "Attestation archive-only failure installed binary"
    Assert-TempDirClean -TempDir $tmpDir -Context "attestation-fail-archive"

    # -VerifyAttestation with gh absent from PATH fails closed
    $noGhPath = (($env:PATH -split ';') | Where-Object { $_ -and -not (Test-Path -LiteralPath (Join-Path $_ "gh.exe")) }) -join ';'
    $res = Invoke-InstallerProcess -InstallerArgs @(
        "-InstallDir", (Join-Path $caseDir "bin-nogh"),
        "-ReleaseBaseUrl", (ConvertTo-FileUri $relDir),
        "-VerifyAttestation"
    ) -IsolatedTempDir $tmpDir -ExtraEnv @{ PATH = $noGhPath }
    Assert-True ($res.ExitCode -ne 0) "Attestation without gh unexpectedly succeeded"
    Assert-Substring -Text $res.Output -Expected "requires the GitHub CLI (gh)" -Context "attestation-no-gh"
    Assert-TempDirClean -TempDir $tmpDir -Context "attestation-no-gh"
    Write-Pass "optional -VerifyAttestation passes expected pins and fails closed on error or missing gh"

    # 14. Reject insecure/malformed base URLs (remote HTTP, localhost userinfo/host confusion, UNC file://///, query/fragment)
    foreach ($badUrl in @(
            "http://example.invalid/releases",
            "http://localhost:@evil.example/x",
            "http://localhost:8080@evil.example/x",
            "http://localhost:/x",
            "http://127.0.0.1:99999/x",
            "http://localhost:8080/x?a=1",
            "http://localhost:8080/x#frag",
            "https://example.invalid/rel?a=1",
            "https://example.invalid/rel#frag",
            "https://user@example.invalid/rel",
            "file://///evil-server/share",
            "file:////evil-server/share",
            "file:///"
        )) {
        $res = Invoke-InstallerProcess -InstallerArgs @(
            "-InstallDir", (Join-Path $WorkRoot "bin-badurl"),
            "-ReleaseBaseUrl", $badUrl
        ) -IsolatedTempDir (Join-Path $WorkRoot "tmp-badurl")
        Assert-True ($res.ExitCode -ne 0) "Bad base URL '$badUrl' unexpectedly succeeded"
    }
    Write-Pass "rejects insecure HTTP, localhost userinfo/host-confusion, query/fragment and UNC file://// base URLs"

    # 15. Reject trailing-newline version/digests, invalid digests, empty explicit flags and UNC install dirs
    $threwNlVer = $false
    try { Assert-StrictVersion -Value "$PinnedVersion`n" } catch { $threwNlVer = $true }
    Assert-True $threwNlVer "Trailing newline version unexpectedly passed Assert-StrictVersion"

    $threwNlDig = $false
    try { Assert-HexDigest -Label "-SourceDigest" -Value (("a" * 40) + "`n") -Length 40 } catch { $threwNlDig = $true }
    Assert-True $threwNlDig "Trailing newline digest unexpectedly passed Assert-HexDigest"

    foreach ($badArgs in @(
            @("-InstallDir", ""),
            @("-InstallDir", "\\evil-server\share\bin"),
            @("-InstallDir", "\/evil-server/share/bin"),
            @("-InstallDir", "/\evil-server\share\bin"),
            @("-InstallDir", "//evil-server/share/bin"),
            @("-InstallDir", "-leading-dash"),
            @("-SourceDigest", ""),
            @("-SignerDigest", ""),
            @("-SourceDigest", "abc"),
            @("-SignerDigest", ("z" * 40))
        )) {
        $res = Invoke-InstallerProcess -InstallerArgs $badArgs -IsolatedTempDir (Join-Path $WorkRoot "tmp-badargs")
        Assert-True ($res.ExitCode -ne 0) "Bad args '$($badArgs -join ' ')' unexpectedly succeeded"
    }
    Write-Pass "rejects trailing-newline version/digests, empty explicit flags, invalid digests and UNC/mixed-UNC install dirs"

    # 16. Relative -InstallDir resolves against PowerShell $PWD (not [Environment]::CurrentDirectory)
    $caseDir = Join-Path $WorkRoot "relative-pwd"
    $envCwdDir = Join-Path $caseDir "env-cwd"
    $psPwdDir = Join-Path $caseDir "ps-pwd"
    $relDir = Join-Path $caseDir "release"
    $tmpDir = Join-Path $caseDir "tmp"
    [void][System.IO.Directory]::CreateDirectory($envCwdDir)
    [void][System.IO.Directory]::CreateDirectory($psPwdDir)
    [void][System.IO.Directory]::CreateDirectory($relDir)
    [void][System.IO.Directory]::CreateDirectory($tmpDir)
    $zp = Join-Path $relDir $ArchiveName
    Write-ZipFixture -ZipPath $zp -StubExePath $StubValidExe -Mode "valid"
    $dg = (Get-FileHash -Algorithm SHA256 -LiteralPath $zp).Hash.ToLowerInvariant()
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $dg -Style "crlf"

    $pwdScript = Join-Path $caseDir "run-pwd.ps1"
    $relUri = ConvertTo-FileUri $relDir
    $pwdScriptContent = @"
`$ErrorActionPreference = "Stop"
`$env:TEMP = '$($tmpDir.Replace("'", "''"))'
`$env:TMP = '$($tmpDir.Replace("'", "''"))'
[System.Environment]::CurrentDirectory = '$($envCwdDir.Replace("'", "''"))'
Set-Location -LiteralPath '$($psPwdDir.Replace("'", "''"))'
& '$($Installer.Replace("'", "''"))' -InstallDir '.\bin' -ReleaseBaseUrl '$($relUri.Replace("'", "''"))'
"@
    [System.IO.File]::WriteAllText($pwdScript, $pwdScriptContent, [System.Text.Encoding]::UTF8)
    $shellArgs = @("-NoProfile", "-NonInteractive")
    if ([System.IO.Path]::GetFileNameWithoutExtension($CurrentShellExe) -ieq "powershell") {
        $shellArgs += @("-ExecutionPolicy", "Bypass")
    }
    $shellArgs += @("-File", $pwdScript)
    $pwdOut = & $CurrentShellExe @shellArgs 2>&1
    Assert-True ($LASTEXITCODE -eq 0) "Relative -InstallDir failed (exit $LASTEXITCODE): $pwdOut"
    Assert-True (Test-Path -LiteralPath (Join-Path $psPwdDir "bin\close-control.exe") -PathType Leaf) "Relative -InstallDir did not install under PowerShell PWD"
    Assert-True (-not (Test-Path -LiteralPath (Join-Path $envCwdDir "bin\close-control.exe"))) "Relative -InstallDir wrongly installed under Environment.CurrentDirectory"
    Assert-TempDirClean -TempDir $tmpDir -Context "relative-pwd"
    Write-Pass "relative -InstallDir resolves against PowerShell PWD instead of Environment.CurrentDirectory"

    # 17. File.Replace backup preservation and automatic rollback (S1)
    $caseDir = Join-Path $WorkRoot "swap-rollback"
    [void][System.IO.Directory]::CreateDirectory($caseDir)
    $dst1 = Join-Path $caseDir "dest1.exe"
    $stg1 = Join-Path $caseDir "stage1.exe"
    $bak1 = Join-Path $caseDir "bak1.exe"
    [System.IO.File]::Copy($StubOldExe, $dst1, $true)
    [System.IO.File]::Copy($StubValidExe, $stg1, $true)
    $threwRestore = $false
    try {
        Invoke-SafeBinarySwap -StagePath $stg1 -DestinationPath $dst1 -BackupPath $bak1 -ReplaceAction {
            param($src, $dst, $bak)
            [void]$src
            [System.IO.File]::Move($dst, $bak)
            throw [System.IO.IOException]::new("Simulated ERROR_UNABLE_TO_MOVE_REPLACEMENT_2")
        }
    }
    catch {
        $threwRestore = $_.Exception.Message -like "*original binary was restored from backup*"
    }
    Assert-True $threwRestore "Expected rollback message after partial replace failure"
    Assert-True (Test-Path -LiteralPath $dst1 -PathType Leaf) "Original binary was not restored to destination"
    Assert-True (((& $dst1 --version).Trim()) -ceq "close-control 1.6.0") "Restored binary identity mismatch"

    $dst2 = Join-Path $caseDir "dest2.exe"
    $stg2 = Join-Path $caseDir "stage2.exe"
    $bak2 = Join-Path $caseDir "bak2.exe"
    [System.IO.File]::Copy($StubOldExe, $dst2, $true)
    [System.IO.File]::Copy($StubValidExe, $stg2, $true)
    $threwRetain = $false
    try {
        Invoke-SafeBinarySwap -StagePath $stg2 -DestinationPath $dst2 -BackupPath $bak2 -ReplaceAction {
            param($src, $dst, $bak)
            [void]$src
            [System.IO.File]::Move($dst, $bak)
            [void][System.IO.Directory]::CreateDirectory($dst)
            throw [System.IO.IOException]::new("Simulated replace failure with blocked destination")
        }
    }
    catch {
        $threwRetain = ($_.Exception.Message -like "*retained at '$bak2'*")
    }
    Assert-True $threwRetain "Expected backup-retention recovery message naming backup path"
    Assert-True (Test-Path -LiteralPath $bak2 -PathType Leaf) "Backup binary was lost when restore failed"
    Assert-True (((& $bak2 --version).Trim()) -ceq "close-control 1.6.0") "Retained backup binary identity mismatch"

    # Also exercise failed swap through Install-CloseControl itself so its finally block is verified (I3)
    $relDir = Join-Path $caseDir "release"
    $destDir = Join-Path $caseDir "e2e-bin"
    [void][System.IO.Directory]::CreateDirectory($relDir)
    [void][System.IO.Directory]::CreateDirectory($destDir)
    $e2eExisting = Join-Path $destDir "close-control.exe"
    [System.IO.File]::Copy($StubOldExe, $e2eExisting, $true)
    $zp = Join-Path $relDir $ArchiveName
    Write-ZipFixture -ZipPath $zp -StubExePath $StubValidExe -Mode "valid"
    $dg = (Get-FileHash -Algorithm SHA256 -LiteralPath $zp).Hash.ToLowerInvariant()
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $dg -Style "crlf"

    $retainedBakPath = $null
    $threwE2eRetain = $false
    try {
        Install-CloseControl `
            -ResolvedVersion $PinnedVersion `
            -ResolvedInstallDir $destDir `
            -InstallDirExplicit $true `
            -OverrideBaseUrl (ConvertTo-FileUri $relDir) `
            -ReplaceAction {
                param($src, $dst, $bak)
                [void]$src
                [System.IO.File]::Move($dst, $bak)
                [void][System.IO.Directory]::CreateDirectory($dst)
                throw [System.IO.IOException]::new("Simulated end-to-end replace failure with blocked destination")
            }
    }
    catch {
        if ($_.Exception.Message -cmatch "retained at '([^']+)'") {
            $retainedBakPath = $Matches[1]
            $threwE2eRetain = $true
        }
    }
    Assert-True $threwE2eRetain "Install-CloseControl did not emit backup-retention recovery message"
    Assert-True (Test-Path -LiteralPath $retainedBakPath -PathType Leaf) "Install-CloseControl finally block deleted retained backup"
    Assert-True (((& $retainedBakPath --version).Trim()) -ceq "close-control 1.6.0") "Install-CloseControl retained backup identity mismatch"
    $e2eStages = @(Get-ChildItem -LiteralPath $destDir -Filter ".close-control.tmp.*" -Force -ErrorAction SilentlyContinue)
    Assert-True ($e2eStages.Count -eq 0) "Install-CloseControl left staging file behind after swap failure"
    Write-Pass "File.Replace failure restores original binary or retains backup through Install-CloseControl finally"

    # 18. Hop-by-hop redirect validation and real loopback HTTP redirect tests (S2, S6)
    $httpsOrigin = [System.Uri]"https://github.com/ryanduguid/accounting-review-pipeline/releases/download/monthly-close-control-plane/v1.6.1/SHA256SUMS"
    $goodCdn = Resolve-ValidatedRedirectUri -CurrentUri $httpsOrigin -LocationHeader "https://objects.githubusercontent.com/asset?sig=abc" -RequireHttps $true
    Assert-True ($goodCdn.Scheme -ceq "https") "Valid HTTPS CDN redirect should be accepted"
    foreach ($badLoc in @(
            "http://objects.githubusercontent.com/asset",
            "file:///C:/Windows/System32/cmd.exe",
            "https://user@evil.example/asset",
            "http://127.0.0.1:8080/downgrade"
        )) {
        $threwRedir = $false
        try { [void](Resolve-ValidatedRedirectUri -CurrentUri $httpsOrigin -LocationHeader $badLoc -RequireHttps $true) }
        catch { $threwRedir = $true }
        Assert-True $threwRedir "HTTPS redirect to '$badLoc' unexpectedly allowed"
    }

    # S2: intermediate HTTPS hop must never downgrade to HTTP even when RequireHttps was initially false
    $threwMidDowngrade = $false
    try { [void](Resolve-ValidatedRedirectUri -CurrentUri $httpsOrigin -LocationHeader "http://127.0.0.1:8080/downgrade" -RequireHttps $false) }
    catch { $threwMidDowngrade = $_.Exception.Message -like "*Refusing insecure redirect from HTTPS*" }
    Assert-True $threwMidDowngrade "Intermediate HTTPS->HTTP downgrade unexpectedly allowed"

    # S6: explicit :80 on 127.0.0.1/localhost (and relative hops from it) allowed, portless http://127.0.0.1/x rejected
    $port80Origin = [System.Uri]"http://127.0.0.1:80/v1/SHA256SUMS"
    $relFrom80 = Resolve-ValidatedRedirectUri -CurrentUri $port80Origin -LocationHeader "../v2/SHA256SUMS" -RequireHttps $false
    Assert-True ($relFrom80.Port -eq 80 -and $relFrom80.AbsolutePath -ceq "/v2/SHA256SUMS") "Relative redirect from explicit :80 should be accepted"
    $relHop2From80 = Resolve-ValidatedRedirectUri -CurrentUri $relFrom80 -LocationHeader "/v3/SHA256SUMS" -RequireHttps $false
    Assert-True ($relHop2From80.Port -eq 80 -and $relHop2From80.AbsolutePath -ceq "/v3/SHA256SUMS") "Second relative redirect from explicit :80 should preserve explicit port"
    $absPort80 = Resolve-ValidatedRedirectUri -CurrentUri $port80Origin -LocationHeader "http://localhost:80/v2/SHA256SUMS" -RequireHttps $false
    Assert-True ($absPort80.Host -ceq "localhost" -and $absPort80.Port -eq 80) "Absolute localhost:80 redirect should be accepted"
    $absUpperPort80 = Resolve-ValidatedRedirectUri -CurrentUri $port80Origin -LocationHeader "HTTP://127.0.0.1:80/v2/SHA256SUMS" -RequireHttps $false
    Assert-True ($absUpperPort80.Host -ceq "127.0.0.1" -and $absUpperPort80.Port -eq 80) "Uppercase HTTP://127.0.0.1:80 redirect should be accepted"
    $schemeRelUpperPort80 = Resolve-ValidatedRedirectUri -CurrentUri $port80Origin -LocationHeader "//LOCALHOST:80/v2/SHA256SUMS" -RequireHttps $false
    Assert-True ($schemeRelUpperPort80.Host -ceq "localhost" -and $schemeRelUpperPort80.Port -eq 80) "Scheme-relative //LOCALHOST:80 redirect should be accepted"
    foreach ($portlessLoc in @("http://127.0.0.1/x", "http://localhost/x", "HTTP://localhost/x", "Http://127.0.0.1/x", "//127.0.0.1/x", "//localhost/x", "\/localhost/x", "/\localhost/x", "\\localhost/x", "\/127.0.0.1/x")) {
        $threwPortless = $false
        try { [void](Resolve-ValidatedRedirectUri -CurrentUri $port80Origin -LocationHeader $portlessLoc -RequireHttps $false) }
        catch { $threwPortless = $true }
        Assert-True $threwPortless "Portless localhost redirect '$portlessLoc' unexpectedly allowed"
    }

    $caseDir = Join-Path $WorkRoot "loopback-redirect"
    $relDir = Join-Path $caseDir "release"
    $tmpDir = Join-Path $caseDir "tmp"
    [void][System.IO.Directory]::CreateDirectory($relDir)
    $zp = Join-Path $relDir $ArchiveName
    Write-ZipFixture -ZipPath $zp -StubExePath $StubValidExe -Mode "valid"
    $dg = (Get-FileHash -Algorithm SHA256 -LiteralPath $zp).Hash.ToLowerInvariant()
    Write-Sha256Manifest -SumsPath (Join-Path $relDir "SHA256SUMS") -ArchiveName $ArchiveName -Digest $dg -Style "crlf"

    $serverExe = Join-Path $caseDir "loopback-server.exe"
    Write-LoopbackRedirectServerExe -OutputExe $serverExe
    $psi = [System.Diagnostics.ProcessStartInfo]::new($serverExe, "`"$relDir`"")
    $psi.RedirectStandardOutput = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $serverProc = [System.Diagnostics.Process]::Start($psi)
    try {
        $portLine = $serverProc.StandardOutput.ReadLine()
        Assert-True (-not [string]::IsNullOrWhiteSpace($portLine)) "Loopback test server failed to report port"
        $port = [int]$portLine.Trim()

        # Forbidden external redirect target rejected before following
        $res = Invoke-InstallerProcess -InstallerArgs @(
            "-InstallDir", (Join-Path $caseDir "bin-evil"),
            "-ReleaseBaseUrl", "http://127.0.0.1:$port/evil-redirect"
        ) -IsolatedTempDir $tmpDir
        Assert-True ($res.ExitCode -ne 0) "Forbidden redirect hop unexpectedly succeeded"
        Assert-Substring -Text $res.Output -Expected "Refusing redirect" -Context "evil-redirect"
        Assert-True (-not (Test-Path -LiteralPath (Join-Path $caseDir "bin-evil\close-control.exe"))) "Evil redirect installed binary"
        Assert-TempDirClean -TempDir $tmpDir -Context "evil-redirect"

        # Excessive redirect loop rejected
        $res = Invoke-InstallerProcess -InstallerArgs @(
            "-InstallDir", (Join-Path $caseDir "bin-loop"),
            "-ReleaseBaseUrl", "http://127.0.0.1:$port/loop"
        ) -IsolatedTempDir $tmpDir
        Assert-True ($res.ExitCode -ne 0) "Redirect loop unexpectedly succeeded"
        Assert-Substring -Text $res.Output -Expected "Too many redirects" -Context "redirect-loop"
        Assert-TempDirClean -TempDir $tmpDir -Context "redirect-loop"

        # Valid bounded localhost redirect succeeds end-to-end
        $validRedirBin = Join-Path $caseDir "bin-ok"
        $res = Invoke-InstallerProcess -InstallerArgs @(
            "-InstallDir", $validRedirBin,
            "-ReleaseBaseUrl", "http://127.0.0.1:$port/redir"
        ) -IsolatedTempDir $tmpDir
        Assert-True ($res.ExitCode -eq 0) "Valid bounded redirect failed: $($res.Output)"
        Assert-True (((& (Join-Path $validRedirBin "close-control.exe") --version).Trim()) -ceq "close-control $PinnedVersion") "Valid redirect installed wrong binary"
        Assert-TempDirClean -TempDir $tmpDir -Context "valid-redirect"
    }
    finally {
        if (-not $serverProc.HasExited) {
            Stop-Process -Id $serverProc.Id -Force -ErrorAction SilentlyContinue
            $serverProc.WaitForExit(5000) | Out-Null
        }
        $serverProc.Dispose()
    }
    Write-Pass "hop-by-hop redirect validation blocks HTTPS downgrades, external hops and redirect loops whilst allowing valid bounded redirects"

    Write-Output "All $($script:PassCount) install.ps1 checks passed."
}
finally {
    if (Test-Path -LiteralPath $WorkRoot) {
        Remove-Item -LiteralPath $WorkRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}
