# Run from a trusted copy. This verifies file integrity, not publisher identity.
param([string]$Bin=$PSScriptRoot)
$ErrorActionPreference='Stop'
$root=(Get-Item -LiteralPath $Bin).FullName
$seen=@{}
foreach($line in Get-Content -LiteralPath "$root/SHA256SUMS.txt"){
    if ($line -notmatch '^([a-f0-9]{64})  ([a-z0-9_.\\/-]+)$'){throw 'Invalid checksum record'}
    $hash=$Matches[1]
    $name=$Matches[2].Replace('/','\')
    if ($name.Split('\') -contains '..' -or $name.StartsWith('\') -or $seen.ContainsKey($name)){throw 'Invalid checksum path'}
    $seen[$name]=$true
    if ((Get-FileHash -LiteralPath (Join-Path $root $name) -Algorithm SHA256).Hash -ne $hash){throw "Digest mismatch for $name"}
}
foreach($name in 'rimescope.exe','rimescope-cli.exe','VERSION'){
    if (!$seen.ContainsKey($name)){throw "Missing checksum for $name"}
}
foreach($file in Get-ChildItem -LiteralPath $root -Recurse -Force -File){
    $key=$file.FullName.Substring($root.Length+1)
    if ($key -ne 'SHA256SUMS.txt' -and !$seen.ContainsKey($key)){throw "Unlisted file $key"}
}
$version=(Get-Content -Raw -LiteralPath "$root/VERSION").Trim()
foreach($program in 'rimescope','rimescope-cli'){
    $reported=& "$root/$program.exe" --version
    if ($LASTEXITCODE -or $reported -ne "$program $version"){throw "Incompatible $program version"}
}
Write-Output "Verified RimeScope $version with $($seen.Count) hashed files"
