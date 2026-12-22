# Stage only explicitly enumerated files. No downloads, tags or network calls.
param([switch]$WithControl,[Parameter(Mandatory)][string]$Destination,[string]$Bin="$PSScriptRoot/target/release")
$ErrorActionPreference='Stop'
if (Test-Path -LiteralPath $Destination) {throw 'Choose a new directory'}
$root=(New-Item -ItemType Directory -Path $Destination).FullName
foreach($name in 'rimescope.exe','rimescope-cli.exe'){
    Copy-Item -LiteralPath (Join-Path $Bin $name) -Destination $root
}
$matchesVersion=Select-String -Path "$PSScriptRoot/Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"'
$version=$matchesVersion.Matches[0].Groups[1].Value
$version | Set-Content -Encoding ascii -LiteralPath "$root/VERSION"
if ($WithControl){
    Copy-Item -LiteralPath "$Bin/examples/staged-control.exe" -Destination $root
}
foreach($name in 'verify-windows.ps1','seek-windows.ps1','docs/panorama-run.md','docs/sensor-links.md','LICENSE','THIRD_PARTY_NOTICES.md','docs/Windows.md','docs/Roadmap.md','smoke-windows.ps1'){
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination $root
}
$sample='crates/rimescope-io/tests/colmap'
foreach($file in 'cameras.txt','images.txt','points3D.txt'){
    $target=Join-Path $root $sample
    New-Item -ItemType Directory -Force -Path $target | Out-Null
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot "$sample/$file") -Destination $target
}
$rows=Get-ChildItem -LiteralPath $root -Recurse -File | Sort-Object FullName | ForEach-Object {
    '{0}  {1}' -f (Get-FileHash -LiteralPath $_.FullName).Hash,$_.FullName.Substring($root.Length+1)
}
$rows | Set-Content -Encoding ascii -LiteralPath (Join-Path $root 'SHA256SUMS.txt')
Write-Output "Staged $($rows.Count) files in $root"
& "$PSScriptRoot/verify-windows.ps1" -Bin $root
