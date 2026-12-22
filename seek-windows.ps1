# PowerShell 7 on Windows. Logs only timestamps and resource counters.
param([Parameter(Mandatory)][string]$Video,[Parameter(Mandatory)][string]$OutputDirectory,
      [string]$Bin=$PSScriptRoot,[ValidateRange(2,10)][int]$Repeats=2)
$ErrorActionPreference='Stop'
$src=(Get-Item -LiteralPath $Video).FullName
if (Test-Path -LiteralPath $OutputDirectory){throw 'Choose a new output folder outside the package'}
$dest=(New-Item -ItemType Directory -Path $OutputDirectory).FullName
$exe=(Get-Item -LiteralPath "$Bin/rimescope.exe").FullName
$version=& $exe --version
$results=@()
for($n=1;$n -le $Repeats;$n++){
    $csv="$dest/seek-$n.csv"
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $proc=Start-Process -FilePath $exe -WindowStyle Hidden -ArgumentList ('video "' + $src + '" --audit-seeks') -PassThru -RedirectStandardOutput $csv -RedirectStandardError "$dest/seek-$n.err"
    $tracked=@{}
    $startedAt=$proc.StartTime
    $samples=@()
    while(!$proc.WaitForExit(200)){
        if ($timer.Elapsed.TotalSeconds -gt 240){
            if (!$proc.HasExited){$proc.Kill($true)}
            throw "Seek timeout on run $n"
        }
        $all=Get-CimInstance -ClassName Win32_Process -Property ProcessId,ParentProcessId,WorkingSetSize,PrivatePageCount,HandleCount,CreationDate
        # Windows reuses PIDs. Discard processes born before their apparent parent.
        $tree=@{}
        $tree[[uint32]$proc.Id]=$startedAt
        do {
            $previous=$tree.Count
            foreach ($row in $all) {
                if ($tree.ContainsKey($row.ParentProcessId) -and $row.CreationDate -ge $tree[$row.ParentProcessId]){
                    $tree[$row.ProcessId]=$row.CreationDate
                }
            }
        } while ($tree.Count -gt $previous)
        $ws=0L
        $privateBytes=0L
        $handles=0
        foreach($row in $all){
            if ($tree.ContainsKey($row.ProcessId) -and $row.CreationDate -ge $startedAt.AddMilliseconds(-1)){
                $tracked[$row.ProcessId]=$row.CreationDate
                $ws+=$row.WorkingSetSize
                $privateBytes+=$row.PrivatePageCount
                $handles+=$row.HandleCount
            }
        }
        $samples+=[pscustomobject]@{ms=$timer.ElapsedMilliseconds;processes=$tree.Count;privateBytes=$privateBytes;workingSet=$ws;handles=$handles}
    }
    $proc.WaitForExit()
    $timer.Stop()
    if (!$samples.Count){throw 'No process samples captured'}
    $samples|Export-Csv -NoTypeInformation -LiteralPath "$dest/tree-$n.csv"
    if($proc.ExitCode -ne 0){throw "Viewer exit $($proc.ExitCode). Inspect seek-$n.err"}
    $rows=@(Import-Csv -LiteralPath $csv)
    if ($rows.Count -ne 23 -or @($rows.target_us|Sort-Object -Unique).Count -ne 23){throw 'Incomplete seek series'}
    if ($n -eq 1){$targets=$rows.target_us -join ','}
    elseif (($rows.target_us -join ',') -ne $targets){throw 'Different targets between runs'}
    foreach($row in $rows){
        foreach($eye in 'front_us','rear_us'){
            if ([Math]::Abs([long]$row.$eye-[long]$row.target_us) -gt [long]$row.interval_us){throw "Out-of-tolerance $eye"}
        }
    }
    Start-Sleep -Milliseconds 600
    foreach($row in Get-CimInstance -ClassName Win32_Process -Property ProcessId,CreationDate){
        if($tracked.ContainsKey($row.ProcessId) -and $tracked[$row.ProcessId] -eq $row.CreationDate){throw "Observed process still alive $($row.ProcessId)"}
    }
    $results+=[pscustomobject]@{
        version=$version;run=$n;seeks=$rows.Count;elapsedMs=$timer.ElapsedMilliseconds;samples=$samples.Count
        observedPrivatePeak=($samples.privateBytes|Measure-Object -Maximum).Maximum
        observedWorkingSetPeak=($samples.workingSet|Measure-Object -Maximum).Maximum
        observedProcessPeak=($samples.processes|Measure-Object -Maximum).Maximum
        observedHandlePeak=($samples.handles|Measure-Object -Maximum).Maximum
    }
    ConvertTo-Json -InputObject $results | Set-Content -LiteralPath "$dest/results.json"
    Write-Output $results[-1]
}
