param([Parameter(Mandatory)][string]$Installer)
# The portable marker gives this test a private settings directory and pipe.
$ErrorActionPreference='Stop'
$installerPath=(Resolve-Path -LiteralPath $Installer).Path
$root=Join-Path (Resolve-Path -LiteralPath 'target').Path ("smoke-"+[guid]::NewGuid().ToString('N'))
$verify=Start-Process -FilePath $installerPath -ArgumentList @('--verify',('"{0}"' -f $root)) -WindowStyle Hidden -PassThru -Wait
if($verify.ExitCode -ne 0){throw 'Embedded policy checks failed'}
$testPath=$root
$root=Join-Path $root 'Arke-YSJ'
New-Item -Path (Join-Path $root 'data') -ItemType Directory | Out-Null
$app=Join-Path $root 'arke.exe'
$cfg=Join-Path $root 'network.ini'
$original=Get-Content -LiteralPath $cfg -Raw
$toolPath=Join-Path $root 'ArkeTools.exe'
if((Test-Path -LiteralPath $toolPath) -or $original -notmatch 'tools=search,' -or $original -notmatch 'history=0'){throw 'Unexpected native tool defaults'}
foreach($test in @('offline','intranet','manual')){
    $setting=$original.Replace("mode=manual","mode=$test")
    if($test -eq 'offline'){$setting=$setting.Replace('api=1','api=0')}
    [IO.File]::WriteAllText($cfg,$setting,[Text.UTF8Encoding]::new($false))
    $p=Start-Process -FilePath $app -ArgumentList '--background' -WorkingDirectory $root -WindowStyle Hidden -PassThru
    try {
        Start-Sleep -Seconds 4
        if($p.HasExited){throw "Unexpected startup exit $test"}
        $psi=[Diagnostics.ProcessStartInfo]::new($app,'--api -')
        $psi.UseShellExecute=$false
        $psi.RedirectStandardInput=$true
        $psi.RedirectStandardOutput=$true
        $psi.CreateNoWindow=$true
        $cli=[Diagnostics.Process]::Start($psi)
        $cli.StandardInput.WriteLine('{"v":1,"cmd":"state","selection":false}')
        $cli.StandardInput.Close()
        $state=$cli.StandardOutput.ReadToEnd() | ConvertFrom-Json
        if(!$cli.WaitForExit(8000) -or $null -eq $state -or ($test -eq 'offline' -and $state.error.message -ne 'Local API disabled') -or ($test -ne 'offline' -and 'windows' -notin $state.PSObject.Properties.Name)){throw "API policy mismatch: $test"}
        if($test -ne 'offline'){
            $probe=[Diagnostics.Process]::Start($psi)
            $probe.StandardInput.WriteLine('{"v":1,"cmd":"commands"}')
            $probe.StandardInput.Close()
            $commands=($probe.StandardOutput.ReadToEnd() | ConvertFrom-Json).commands.id
            if(!$probe.WaitForExit(8000) -or 'refresh' -notin $commands -or 'directory_commands' -in $commands -or 'local_tools' -in $commands){throw 'Unsafe or missing command list'}
        }
        $helpers=@(Get-Process -Name ArkeTools,ArkePanel,ArkeRemote,ArkeSerial -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($root+'\',[StringComparison]::OrdinalIgnoreCase) })
        if($helpers.Count -gt 0){throw 'Tools started before use'}
        $workers=@(Get-Process -Name ArkeShell -ErrorAction SilentlyContinue | Where-Object Path -eq (Join-Path $root 'ArkeShell.exe'))
        $tcp=@(Get-NetTCPConnection | Where-Object OwningProcess -eq $p.Id)
        $udp=@(Get-NetUDPEndpoint | Where-Object OwningProcess -eq $p.Id)
        [pscustomobject]@{Mode=$test;API=('windows' -in $state.PSObject.Properties.Name);MenuPreloads=$workers.Count;ToolPreloads=$helpers.Count;TCP=$tcp.Count;UDP=$udp.Count}
        if($tcp.Count -gt 0 -or $udp.Count -gt 0){throw "Unexpected idle endpoint $test"}
        if($workers.Count -gt 0){throw "Unexpected menu host startup"}
    } finally {
        $stop=Start-Process -FilePath $app -ArgumentList '--quit' -WindowStyle Hidden -PassThru
        if(!$stop.WaitForExit(15000) -or $stop.ExitCode -ne 0 -or !$p.WaitForExit(12000) -or $p.ExitCode -ne 0){throw "Portable test did not exit: $root"}
    }
}
[IO.File]::WriteAllText($cfg,$original,[Text.UTF8Encoding]::new($false))
Write-Verbose "Isolated smoke files in $testPath"
