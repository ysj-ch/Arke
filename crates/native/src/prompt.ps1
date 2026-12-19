function global:prompt {
    $ok = $?
    $here = if ($pwd.Provider.Name -eq 'FileSystem') { $pwd.ProviderPath }
    try {
        $entry = Microsoft.PowerShell.Core\Get-History -Count 1 -ErrorAction Stop
        if ($null -ne $entry -and $entry.Id -gt $global:ArkeLastId) {
            $global:ArkeLastId = $entry.Id
            $line = [string]$entry.CommandLine
            $allow = $global:ArkePreviousDir -and $line.Length -le 512 -and $line -notmatch '[\x00-\x1f\x7f]|^\s|pass|token|secret|credential|bearer|authorization|api[-_]?key|cookie|://|^Set-Location -LiteralPath '
            if ($allow -and (Get-Module PSReadLine)) {
                $opt = Get-PSReadLineOption -ErrorAction Stop
                $allow = $opt.HistorySaveStyle -ne 'SaveNothing'
                if ($allow -and $null -ne $opt.AddToHistoryHandler) {
                    $result = $opt.AddToHistoryHandler.Invoke($line)
                    $allow = [string]$result -in 'True','MemoryAndFile'
                }
            }
            if ($allow) {
                $d = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($global:ArkePreviousDir))
                $c = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($line))
                $ms = [Math]::Max(0L,[long]($entry.EndExecutionTime - $entry.StartExecutionTime).TotalMilliseconds)
                $success = [int]($ok -and $entry.ExecutionStatus -eq 'Completed')
                [Console]::Write(([string][char]27)+']7;file://__TOKEN__.cmd/'+$entry.Id+':'+$success+':'+$ms+':'+$d+':'+$c+[char]7)
            }
        }
    } catch {}
    $global:ArkePreviousDir = $here
    if ($here) { [Console]::Write(([string][char]27)+']7;file://__TOKEN__/'+$here.Replace('\','/')+[char]7) }
    'PS '+$pwd.Path+'> '
}
