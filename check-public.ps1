$ErrorActionPreference = 'Stop'
$files = git ls-files
if ($LASTEXITCODE) { throw 'Cannot list tracked files' }
$total = 0
foreach ($path in $files) {
    if ($path -eq 'docs/samples/slam/geometry/landmarks.ply' -and (Get-FileHash -LiteralPath $path).Hash -eq '04370CCA2E1132553C8E6C07E5414ED01A10CE1F526A208063145976D328EFBA') { continue }
    if ($path -match '(?i)\.(rimv|insv|osv|lrp|mp4|mov|rrd|npz|safetensors|ckpt|pt|onnx|log|zip|exe|dll|bin|ply|jpg|png)$') { throw "Local asset tracked: $path" }
    $size = (Get-Item -LiteralPath $path).Length
    if ($size -gt 524288) { throw "File over 512 KiB: $path" }
    $total += $size
}
if ($total -gt 8388608) { throw 'Source tree exceeds 8 MiB. Review tracked assets.' }
Write-Output "Tracked source bytes: $total"
