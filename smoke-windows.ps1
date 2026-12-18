# Offline desktop smoke. Run in an interactive Windows session after cargo build --locked.
param([string]$Bin = "$PSScriptRoot/target/debug")
$ErrorActionPreference = 'Stop'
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
    "Standalone smoke passed in $root"
} finally {
    Pop-Location
    $env:PATH,$env:APPDATA,$env:LOCALAPPDATA = $old
}
