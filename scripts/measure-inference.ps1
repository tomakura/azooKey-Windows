param(
    [ValidateSet('cpu','cuda','vulkan')][string]$Backend = 'cuda',
    [string]$Label = 'baseline',
    [string]$SwiftDll,
    [string]$ServerExe,
    [ValidateRange(1,8)][int]$InferenceLimit = 1,
    [ValidateSet('inference_latency','conversion_quality','input_latency','first_use')][string]$Benchmark = 'inference_latency',
    [switch]$RequireGpuOffload,
    # A staged package such as build/release can stand in for an installed copy.
    [string]$PackageRoot = (Join-Path $env:ProgramFiles 'Azookey'),
    [ValidateSet('default','hard','heldout','heldout2','right')][string]$QualitySet = 'default',
    # Compare another Zenzai model without changing the package.
    [string]$ModelPath = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$installed = (Resolve-Path -LiteralPath $PackageRoot).Path
$root = Join-Path $repo ('target/verification/inference-' + $Label + '-' + $Backend)
$engine = Join-Path $root 'engine'
$profile = Join-Path $root 'profile'
New-Item -ItemType Directory -Path $engine,(Join-Path $profile 'Azookey') -Force | Out-Null
Copy-Item -Path (Join-Path $installed '*.dll') -Destination $engine -Force
$serverSource = if ($ServerExe) { $ServerExe } else { Join-Path $installed 'azookey-server.exe' }
Copy-Item -LiteralPath $serverSource -Destination (Join-Path $engine 'azookey-server.exe') -Force
if ($SwiftDll) {
    Copy-Item -LiteralPath $SwiftDll -Destination (Join-Path $engine 'azookey-server.dll') -Force
    # A freshly built DLL needs the runtime of the toolchain that built it, not the installed one.
    $runtime = Get-ChildItem -LiteralPath (Join-Path $env:LOCALAPPDATA 'Programs/Swift/Runtimes') -Directory |
        Sort-Object { [version]$_.Name } | Select-Object -Last 1
    Copy-Item -Path (Join-Path $runtime.FullName 'usr/bin/*.dll') -Destination $engine -Force
}
# Re-point links on every run, so a rerun with the same label and another package does not keep
# the previous package's model or dictionaries. Only the link is deleted, never its target.
function Set-EngineLink([string]$Path, [string]$Target, [string]$Type) {
    if (Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue) {
        if ($Type -eq 'Junction') { [System.IO.Directory]::Delete($Path) } else { [System.IO.File]::Delete($Path) }
    }
    New-Item -ItemType $Type -Path $Path -Target $Target | Out-Null
}
foreach ($directory in (Get-ChildItem -LiteralPath $installed -Directory | Where-Object { $_.Name -in @('Dictionary','EmojiDictionary') })) {
    Set-EngineLink (Join-Path $engine $directory.Name) $directory.FullName 'Junction'
}
$resourceRoot = if ($SwiftDll) { Split-Path $SwiftDll -Parent } else { $installed }
foreach ($directory in (Get-ChildItem -LiteralPath $resourceRoot -Directory -Filter '*.resources')) {
    Set-EngineLink (Join-Path $engine $directory.Name) $directory.FullName 'Junction'
}
Set-EngineLink (Join-Path $engine 'zenz.gguf') (Join-Path $installed 'zenz.gguf') 'HardLink'
$settings = Join-Path $installed 'settings.json'
# A staged package has no settings.json; the installer ships the repository default.
if (!(Test-Path -LiteralPath $settings)) { $settings = Join-Path $repo 'settings.json' }
$config = Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json
$config.zenzai.enable = $true
$config.zenzai.backend = $Backend
$config.zenzai.inference_limit = $InferenceLimit
$config.zenzai.model_path = if ($ModelPath) { (Resolve-Path -LiteralPath $ModelPath).Path } else { '' }
$config.conversion.live_conversion = $false
$config.learning.enable = $false
$config | ConvertTo-Json -Depth 20 | Set-Content -LiteralPath (Join-Path $profile 'Azookey/settings.json') -Encoding utf8
if ($Benchmark -eq 'input_latency') {
    [IO.File]::WriteAllText((Join-Path $profile 'Azookey/user_dictionary.tsv'),
        "こでっくす`t検証専用語`t固有名詞`n", [Text.UTF8Encoding]::new($false))
}
$originalAppdata = $env:APPDATA
$originalPath = $env:PATH
$originalInstance = $env:AZOOKEY_INSTANCE
$originalQualitySet = $env:AZOOKEY_QUALITY_SET
$server = $null
try {
    $env:APPDATA = $profile
    $env:AZOOKEY_INSTANCE = 'inference-' + $Label + '-' + $Backend
    # ValidateSet accepts any case, but the benchmark matches lowercase names.
    $env:AZOOKEY_QUALITY_SET = $QualitySet.ToLowerInvariant()
    # A fresh DLL links against the repository's llama.lib, so pair it with the matching llama.dll.
    $llamaRoot = if ($SwiftDll) { $repo } else { $installed }
    $env:PATH = (Join-Path $llamaRoot ('llama_' + $Backend)) + ';' + $originalPath
    $log = Join-Path $root 'server.log'
    $server = Start-Process -FilePath (Join-Path $engine 'azookey-server.exe') -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -RedirectStandardError (Join-Path $root 'server-error.log')
    $ready = $false
    for ($attempt = 0; $attempt -lt 60; $attempt++) {
        Start-Sleep -Milliseconds 500
        $server.Refresh()
        if ($server.HasExited) { throw 'Test server exited' }
        if ((Get-Content -LiteralPath $log -Raw) -match 'listening') { $ready = $true; break }
    }
    if (!$ready) { throw 'Test server failed to start' }
    & (Join-Path $repo ('target/debug/examples/' + $Benchmark + '.exe')) > (Join-Path $root 'results.json')
    if ($LASTEXITCODE -ne 0) { throw 'Inference benchmark failed' }
    # Include startup so CPU totals are comparable only between runs of the same benchmark.
    $server.Refresh()
    @{ server_cpu_ms = [int]$server.TotalProcessorTime.TotalMilliseconds } | ConvertTo-Json |
        Set-Content -LiteralPath (Join-Path $root 'cpu.json') -Encoding utf8
    if ($RequireGpuOffload) {
        $errorLog = Get-Content -LiteralPath (Join-Path $root 'server-error.log') -Raw
        if ($errorLog -notmatch 'offloaded (\d+)/(\d+) layers to GPU' -or
            [int]$Matches[1] -le 0 -or $Matches[1] -ne $Matches[2]) {
            throw 'The model was not fully offloaded to the GPU'
        }
    }
} finally {
    if ($server -and !$server.HasExited) { Stop-Process -Id $server.Id -Force; $server.WaitForExit() }
    $env:APPDATA = $originalAppdata
    $env:PATH = $originalPath
    $env:AZOOKEY_INSTANCE = $originalInstance
    $env:AZOOKEY_QUALITY_SET = $originalQualitySet
}
Get-Content -LiteralPath (Join-Path $root 'results.json')
