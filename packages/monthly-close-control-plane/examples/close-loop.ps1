# Copyright 2026 Ryan Duguid
# SPDX-License-Identifier: AGPL-3.0-or-later
# Additional terms under AGPL-3.0 section 7(b): see NOTICE.

# Local-file monthly close loop. No Xero OAuth.
#
# 1. close-control review of the co-located Elizabeth Anne Alexander same-FY
#    sample TBs into close-control-demo/gateway-tb-loop in the checkout's parent.
# 2. elizabeth-anne-alexander evaluate against that package's bundled samples/
#    context, if the native CLI or Cargo crate is available. Context is never this package's
#    examples/ (the Varrock June/July pair crosses the 1 July FY reset).
#
# Set ELIZABETH_ANNE_ALEXANDER_ROOT only when using a separate checkout.

[CmdletBinding()]
param(
    [string]$GatewayRoot
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
# close-control exits 2 for a REVIEW pack. PowerShell 7+ would otherwise treat
# that native exit as a terminating error when this preference is on.
if (Get-Variable -Name PSNativeCommandUseErrorActionPreference -ErrorAction SilentlyContinue) {
    $PSNativeCommandUseErrorActionPreference = $false
}

if (-not $PSScriptRoot) {
    throw "Run examples/close-loop.ps1 as a file."
}

$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $RepoRoot

if (-not $GatewayRoot) {
    $GatewayRoot = $env:ELIZABETH_ANNE_ALEXANDER_ROOT
}
if (-not $GatewayRoot) {
    $GatewayRoot = Join-Path (Split-Path -Parent $RepoRoot) "elizabeth-anne-alexander"
}

function Get-NativeApplication([string]$Name) {
    Get-Command $Name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
}

$driver = Get-NativeApplication 'close-control-loop'
if ($driver) {
    & $driver.Source --gateway-root $GatewayRoot
    if ($LASTEXITCODE -ne 0) { throw "close-control-loop failed with exit code $LASTEXITCODE." }
    return
}
$close = Get-NativeApplication 'close-control'
$gateway = Get-NativeApplication 'elizabeth-anne-alexander'
$cargo = Get-NativeApplication 'cargo'

$SampleDir = Join-Path $GatewayRoot "elizabeth_anne_alexander"
$SampleDir = Join-Path $SampleDir "samples"
$SampleDir = Join-Path $SampleDir "inputs"
$CurrentCsv = Join-Path $SampleDir "sample-tb-2026-06-30.csv"
$PriorCsv = Join-Path $SampleDir "sample-tb-2026-05-31.csv"

if (-not ((Test-Path -LiteralPath $CurrentCsv) -and (Test-Path -LiteralPath $PriorCsv))) {
    throw @"
Cannot find the gateway same-FY sample TBs:
  $CurrentCsv
  $PriorCsv
Use the Accounting Review Pipeline checkout with packages/elizabeth-anne-alexander, or set ELIZABETH_ANNE_ALEXANDER_ROOT to a separate checkout.
Do not substitute examples/current_trial_balance.csv and examples/prior_trial_balance.csv: that Varrock June/July pair crosses the 1 July financial-year reset and cannot feed the gateway.
"@
}

function Invoke-NativeCli {
    param(
        [Parameter(Mandatory = $true)][string]$CommandName,
        [Parameter(Mandatory = $true)][string]$ComponentRoot,
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        $Executable
    )
    if ($Executable) {
        & $Executable.Source @Arguments
        return
    }
    if (-not (Test-Path -LiteralPath (Join-Path $ComponentRoot "Cargo.toml"))) {
        throw "Cannot find the native $CommandName crate at $ComponentRoot."
    }
    if (-not $cargo) { throw "Cargo is required to run $CommandName from $ComponentRoot." }
    Push-Location -LiteralPath $ComponentRoot
    try { & $cargo.Source run --locked --release --bin $CommandName -- @Arguments }
    finally { Pop-Location }
}

# Beside the checkout, not inside it: close-control refuses an --output
# directory under version control, because a pack names a client's accounts and
# balances and a .gitignore entry is a convention the next commit can waive.
# $RepoRoot is this package's directory, and this script already assumes the
# co-located layout, so 3 levels leave the checkout behind:
# monthly-close-control-plane -> packages -> the checkout root -> its parent.
# This is the ../../../close-control-demo of close-loop.md and the README.
$DemoParent = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $RepoRoot))
$OutputDir = Join-Path $DemoParent "close-control-demo"
$OutputDir = Join-Path $OutputDir "gateway-tb-loop"
$ReviewArgs = @(
    "review",
    "--current", $CurrentCsv,
    "--prior", $PriorCsv,
    "--output", $OutputDir
)

Write-Host "close-control review -> $OutputDir"
Invoke-NativeCli -CommandName "close-control" -ComponentRoot $RepoRoot -Arguments $ReviewArgs -Executable $close
# 0 = PASS, 2 = REVIEW/BLOCKED pack. 1 is a malformed input or unusable --output.
if ($LASTEXITCODE -notin 0, 2) {
    throw "close-control failed with exit code $LASTEXITCODE."
}

$EvaluateArgs = @(
    "evaluate",
    "--context", "samples/contexts/sample-monthly-variance.context.json",
    "--request", "samples/requests/sample-revenue-variance.request.json",
    "--policy", "policy/demo-policy-v1.json",
    "--out", "build/gateway-tb-loop"
)

if ($null -ne $gateway -or (Test-Path -LiteralPath (Join-Path $GatewayRoot "Cargo.toml"))) {
    Write-Host "elizabeth-anne-alexander evaluate (bundled package samples/, not close-control examples/)"
    Invoke-NativeCli -CommandName "elizabeth-anne-alexander" -ComponentRoot $GatewayRoot -Arguments $EvaluateArgs -Executable $gateway
    if ($LASTEXITCODE -ne 0) {
        throw "elizabeth-anne-alexander evaluate failed with exit code $LASTEXITCODE."
    }
}
else {
    Write-Host "Skipping gateway evaluate: the native executable and Cargo crate are unavailable."
}
