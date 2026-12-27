# Source/version and hermetic test gates (temporary fixtures only); no build, network, signing or publishing.
[CmdletBinding()]
param([ValidateNotNullOrEmpty()][string]$ReleaseTag)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $root
try {
    $version = (Get-Content -LiteralPath 'package.json' -Raw | ConvertFrom-Json).version
    $sourceTag = "v$version"
    $gateArgs = @('-B', 'tools/check_release.py', $sourceTag)
    if ($PSBoundParameters.ContainsKey('ReleaseTag')) {
        if ($ReleaseTag -cne $sourceTag) { throw "Requested release tag differs from package.json: $sourceTag" }
        # Never pass --candidate in a release job. The existing stable validator rejects every suffix.
    } elseif ($version.Contains('-')) {
        $gateArgs += '--candidate'
    }
    & python @gateArgs
    if ($LASTEXITCODE -ne 0) { throw 'Source/release channel validation failed' }

    & python -B -m unittest discover -s tools -p 'test_*.py'
    if ($LASTEXITCODE -ne 0) { throw 'Python release regression tests failed' }

    $testFiles = @(Get-ChildItem -LiteralPath tools -File -Filter 'test_*.cjs' |
        Sort-Object Name | ForEach-Object { $_.FullName })
    if ($testFiles.Count -eq 0) { throw 'No frontend regression tests found' }
    & node --test @testFiles
    if ($LASTEXITCODE -ne 0) { throw 'Frontend regression tests failed' }
} finally {
    Pop-Location
}
