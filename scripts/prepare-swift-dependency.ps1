$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$checkout = Join-Path $repo 'server-swift/.build/checkouts/AzooKeyKanaKanjiConverter'
$revision = & git -C $checkout rev-parse HEAD
if ($LASTEXITCODE -ne 0 -or $revision -ne 'bbef9d2d99a2e9e69ac3f7e2e07b08474de59a81') {
    throw 'Resolve the pinned Swift dependency before applying its patches'
}
# Apply every local patch in name order; each one is skipped when it is already applied.
foreach ($patch in (Get-ChildItem -LiteralPath (Join-Path $repo 'server-swift/patches') -Filter '*.patch' | Sort-Object Name)) {
    # An unapplied patch is an expected nonzero result, including under Windows PowerShell 5.
    $previousPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        & git -C $checkout apply --reverse --check $patch.FullName 2>$null
        $alreadyApplied = $LASTEXITCODE -eq 0
    } finally {
        $ErrorActionPreference = $previousPreference
    }
    if ($alreadyApplied) { continue }
    & git -C $checkout apply --check $patch.FullName
    if ($LASTEXITCODE -ne 0) { throw "$($patch.Name) conflicts with the dependency checkout" }
    # SwiftPM marks checkout files read-only.
    foreach ($line in (Get-Content -LiteralPath $patch.FullName | Where-Object { $_ -like '+++ b/*' })) {
        (Get-Item -LiteralPath (Join-Path $checkout $line.Substring(6))).IsReadOnly = $false
    }
    & git -C $checkout apply $patch.FullName
    if ($LASTEXITCODE -ne 0) { throw "Failed to apply $($patch.Name)" }
}
