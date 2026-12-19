$ErrorActionPreference = 'Stop'
$files = git ls-files
if ($LASTEXITCODE) { throw 'Cannot list tracked files' }
$pinned = @{
    'docs/samples/slam/geometry/landmarks.ply' = '04370CCA2E1132553C8E6C07E5414ED01A10CE1F526A208063145976D328EFBA'
    'docs/images/geometry.webp'                = 'DD7DF1E87EC850F560D00CF584D2ED48C5028CF37EEDFFE1D3FA547FF8C0AEE2'
    'docs/images/launch.webp'                  = '0E3DB873402F322B58A80598F08E1FBBD628EF2BDC67914424D9708540A36289'
    'docs/images/wipe.webp'                    = '1CF0A6D4E384D02BD4487FF9177D6095047D57734E281F73C33E055343059E7B'
}
$total = 0
foreach ($path in $files) {
    $allowed = $pinned.ContainsKey($path) -and (Get-FileHash -LiteralPath $path).Hash -eq $pinned[$path]
    if (-not $allowed -and $path -match '(?i)\.(rimv|insv|osv|lrp|mp4|mov|rrd|npz|safetensors|ckpt|pt|onnx|log|zip|exe|dll|bin|ply|jpg|png|webp)$') { throw "Local asset tracked: $path" }
    $size = (Get-Item -LiteralPath $path).Length
    if ($size -gt 524288) { throw "File over 512 KiB: $path" }
    $total += $size
}
if ($total -gt 8388608) { throw 'Source tree exceeds 8 MiB. Review tracked assets.' }
Write-Output "Tracked source bytes: $total"
