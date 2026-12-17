#requires -Version 5.1
[CmdletBinding(SupportsShouldProcess)]
param(
    [ValidateSet('Status', 'Block', 'Undo')][string]$Action='Status',
    [ValidateSet('Menu', 'App')][string]$Target='Menu'
)
$ErrorActionPreference='Stop'
$name=if($Target -eq 'Menu'){'ArkeShell.exe'}else{'arke.exe'}
$program=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) "Programs\Arke-YSJ\$name"
$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$id="Arke-YSJ-$sid-$Target-Outbound"
$existing=Get-NetFirewallRule -Name $id -ErrorAction SilentlyContinue
if($existing){
    $filter=Get-NetFirewallApplicationFilter -AssociatedNetFirewallRule $existing
    if($filter.Program -ne $program -or $existing.Direction -ne 'Outbound' -or $existing.Action -ne 'Block'){
        throw 'Unexpected rule with the same ID. Nothing changed.'
    }
}
switch($Action){
    'Status' { [pscustomobject]@{Program=$program;Rule=$id;Enabled=($null -ne $existing -and $existing.Enabled -eq 'True')} }
    'Block' {
        if(!(Test-Path -LiteralPath $program -PathType Leaf)){throw 'Install Arke YSJ first.'}
        if(!$existing -and $PSCmdlet.ShouldProcess($program,'Block outbound connections on all network profiles')){
            New-NetFirewallRule -Name $id -DisplayName "Arke YSJ $Target ($sid)" -Program $program -Direction Outbound -Action Block -Profile Any
        }
    }
    'Undo' {
        if($existing -and $PSCmdlet.ShouldProcess($id,'Remove the Arke YSJ outbound block created by this script')){
            Remove-NetFirewallRule -Name $id
        }
    }
}
