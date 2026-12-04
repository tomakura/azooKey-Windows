param([string]$PackagePath = (Join-Path $PSScriptRoot '../build/release'))
$ErrorActionPreference = 'Stop'
$package = (Resolve-Path -LiteralPath $PackagePath).Path
$manifest = Get-Content -LiteralPath (Join-Path $package 'manifest.json') -Raw | ConvertFrom-Json
foreach ($item in $manifest) {
    $path = Join-Path $package $item.path
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $item.sha256) { throw "Hash mismatch: $($item.path)" }
    if ((Get-Item -LiteralPath $path).Length -ne $item.bytes) { throw "Size mismatch: $($item.path)" }
}
$files = @(Get-ChildItem -LiteralPath $package -Recurse -File | Where-Object Name -ne 'manifest.json')
if ($files.Count -ne @($manifest).Count) { throw 'Manifest does not cover all package files' }
function Assert-Machine([string]$RelativePath, [uint16]$Expected) {
    $stream = [IO.File]::OpenRead((Join-Path $package $RelativePath))
    $reader = [IO.BinaryReader]::new($stream)
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Not a PE binary: $RelativePath" }
        $stream.Position = 0x3c
        $offset = $reader.ReadInt32()
        $stream.Position = $offset
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $Expected) { throw "Wrong architecture: $RelativePath" }
    } finally { $reader.Dispose(); $stream.Dispose() }
}
function Assert-Subsystem([string]$RelativePath, [uint16]$Expected) {
    $stream = [IO.File]::OpenRead((Join-Path $package $RelativePath))
    $reader = [IO.BinaryReader]::new($stream)
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Not a PE binary: $RelativePath" }
        $stream.Position = 0x3c
        $offset = $reader.ReadInt32()
        $stream.Position = $offset
        if ($reader.ReadUInt32() -ne 0x4550) { throw "Invalid PE signature: $RelativePath" }
        $stream.Position = $offset + 24
        $magic = $reader.ReadUInt16()
        if ($magic -ne 0x10b -and $magic -ne 0x20b) { throw "Unknown PE optional header magic: $RelativePath" }
        $stream.Position = $offset + 24 + 68
        $subsystem = $reader.ReadUInt16()
        if ($subsystem -ne $Expected) { throw "Wrong PE subsystem for ${RelativePath}: expected $Expected, got $subsystem" }
    } finally { $reader.Dispose(); $stream.Dispose() }
}
foreach ($file in @('azookey-server.exe','azookey_settings.exe','launcher.exe','ui.exe','azookey_windows.dll','azookey-server.dll','llama_cpu/llama.dll','llama_cuda/llama.dll','llama_vulkan/llama.dll')) { Assert-Machine $file 0x8664 }
# GUI apps must use IMAGE_SUBSYSTEM_WINDOWS_GUI (2) so launching them never opens a console window.
foreach ($gui in @('launcher.exe','ui.exe','azookey_settings.exe')) { Assert-Subsystem $gui 2 }
Assert-Machine 'x86/azookey_windows.dll' 0x14c
# The CUDA backend needs matching cuBLAS and cudart DLLs bundled alongside ggml-cuda.dll.
foreach ($pattern in @('cublas64_*.dll','cublasLt64_*.dll','cudart64_*.dll')) {
    $matched = @(Get-ChildItem -LiteralPath (Join-Path $package 'llama_cuda') -File -Filter $pattern)
    if ($matched.Count -eq 0) { throw "Missing CUDA runtime DLL in llama_cuda: $pattern" }
    foreach ($dll in $matched) { Assert-Machine "llama_cuda/$($dll.Name)" 0x8664 }
}
foreach ($resource in @('Dictionary','EmojiDictionary','swiftCore.dll','zenz.gguf','licenses/scowl.txt','licenses/zenz.txt','azookey-server_azookey-server.resources/english-words.txt')) {
    if (!(Test-Path -LiteralPath (Join-Path $package $resource))) { throw "Missing resource: $resource" }
}
if (!(Get-ChildItem -LiteralPath $package -Directory -Filter '*.resources')) { throw 'Missing Swift resource bundles' }
Write-Output "Verified $($files.Count) package files, SHA256 hashes, resources, and x64/x86 architectures."
