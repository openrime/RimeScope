# Offline desktop smoke. Run in an interactive Windows session after cargo build --locked.
param([string]$Bin = $(if(Test-Path -LiteralPath "$PSScriptRoot/VERSION"){$PSScriptRoot}else{"$PSScriptRoot/target/debug"}))
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath "$Bin/SHA256SUMS.txt"){ & "$PSScriptRoot/verify-windows.ps1" -Bin $Bin }
$Bin=(Get-Item -LiteralPath $Bin).FullName
$root = Join-Path ([IO.Path]::GetTempPath()) ("scope-" + [guid]::NewGuid().ToString('N'))
$binDir = Join-Path $root bin
New-Item -ItemType Directory -Path $binDir | Out-Null
Copy-Item -LiteralPath "$Bin/rimescope.exe","$Bin/rimescope-cli.exe" -Destination $binDir
Copy-Item -LiteralPath "$PSScriptRoot/crates/rimescope-io/tests/colmap" -Recurse -Destination "$root/model"
$ff = (Get-Command ffmpeg.exe).Source
$probe = (Get-Command ffprobe.exe).Source
$old = @($env:PATH,$env:APPDATA,$env:LOCALAPPDATA)
Push-Location $root
try {
    $env:PATH = "$binDir;$env:SystemRoot/system32;$env:SystemRoot"
    $env:APPDATA = "$root/config"
    $env:LOCALAPPDATA = "$root/cache"
    New-Item -ItemType Directory -Path $env:APPDATA,$env:LOCALAPPDATA | Out-Null
    & $ff -v error -f lavfi -i testsrc2=s=512x512:r=30:d=5 -map 0:v -map 0:v -c:v libx264 -g 30 -bf 2 -movflags +frag_keyframe+empty_moov+default_base_moof sample.mp4
    if ($LASTEXITCODE) { throw "Failed to generate sample" }
    rimescope-cli.exe probe sample.mp4 0 2> missing-probe.log
    if (!$LASTEXITCODE -or !(Select-String -Quiet -Path missing-probe.log -Pattern 'ffprobe')) { throw "Expected missing ffprobe" }
    Copy-Item -LiteralPath $probe -Destination $binDir
    rimescope-cli.exe probe sample.mp4 0 2> missing-decoder.log
    if (!$LASTEXITCODE -or !(Select-String -Quiet -Path missing-decoder.log -Pattern 'Install FFmpeg')) { throw "Expected missing FFmpeg" }
    Copy-Item -LiteralPath $ff -Destination $binDir
    rimescope-cli.exe decode sample.mp4
    if ($LASTEXITCODE) { throw "Failed to decode" }
    rimescope.exe model synthetic.rrd
    if ($LASTEXITCODE -or !(Test-Path synthetic.rrd)) { throw "Save failed" }
    function Start-ScopeSmoke([string]$Arguments,[bool]$AutoClose) {
        $p=Start-Process -WindowStyle Hidden -FilePath "$binDir/rimescope.exe" -ArgumentList $Arguments -PassThru -RedirectStandardError "$root/$Arguments.err" -RedirectStandardOutput "$root/$Arguments.out"
        if ($AutoClose) {
            if (!$p.WaitForExit(100000) -or $p.ExitCode -ne 0) { throw "Playback check failed in $root" }
        } else {
            for ($i=0;$i -lt 60;$i++) {
                Start-Sleep -Milliseconds 250
                $p.Refresh()
                if ($p.MainWindowHandle -ne 0) { break }
            }
            Start-Sleep -Seconds 6
            $p.Refresh()
            if ($p.HasExited -or !$p.Responding -or $p.MainWindowHandle -eq 0) { throw "Viewer did not open" }
            for ($i=0; $i -lt 3 -and !$p.HasExited; $i++) {
                $p.Refresh()
                if ($p.MainWindowHandle -ne 0) { $null=$p.CloseMainWindow() }
                $null=$p.WaitForExit(5000)
            }
            if (!$p.HasExited -or $p.ExitCode) { throw "Viewer did not close for $Arguments in $root" }
        }
        Get-Content "$root/$Arguments.out"
    }
    Start-ScopeSmoke 'synthetic.rrd' $false
    Start-ScopeSmoke 'video sample.mp4 --audit-playback' $true
    Start-ScopeSmoke 'model' $false
    if (Test-Path -LiteralPath "$Bin/staged-control.exe"){
        & "$Bin/staged-control.exe" exercise "$root/control"
        if ($LASTEXITCODE) {throw "Control exercise failed"}
        Rename-Item -LiteralPath "$root/control" -NewName 'moved control'
        rimescope-cli.exe experiment "$root/moved control"
        if ($LASTEXITCODE) {throw "Independent review failed"}
        $provider="$Bin/staged-control.exe"
        & $provider generate "$root/inputs"
        if ($LASTEXITCODE) {throw 'Cannot generate control'}
        $pair=@($provider,"$root/inputs/input.gray","$root/pair",0,2,1,'fixed','fine')
        Rename-Item -LiteralPath "$root/inputs/labels.gray" -NewName 'withheld.gray'
        rimescope-cli.exe pair @pair 2> interrupted.log
        if (!$LASTEXITCODE -or !(Test-Path "$root/pair/audit-a-001/failure.json")){throw 'Missing labels did not interrupt the audit'}
        Rename-Item -LiteralPath "$root/inputs/withheld.gray" -NewName 'labels.gray'
        $trained=Get-FileHash "$root/pair/train-a-001/training/trained.bin"
        rimescope-cli.exe resume-pair @pair
        if ($LASTEXITCODE -or !(Test-Path "$root/pair/experiment.json") -or (Test-Path "$root/pair/train-a-002") -or (Get-FileHash $trained.Path).Hash -ne $trained.Hash){throw 'Failed to reuse training'}
        Rename-Item -LiteralPath "$root/pair/audit-b-001/eye-held/1-0.png" -NewName 'missing.png'
        rimescope-cli.exe experiment "$root/pair" 2> missing-panel.log
        if (!$LASTEXITCODE -or !(Select-String -Quiet -Path missing-panel.log -Pattern '1-0.png')){throw 'Missing panel was accepted'}
        Rename-Item -LiteralPath "$root/pair/audit-b-001/eye-held/missing.png" -NewName '1-0.png'
    }
    "Standalone smoke passed in $root"
} finally {
    Pop-Location
    $env:PATH,$env:APPDATA,$env:LOCALAPPDATA = $old
}
