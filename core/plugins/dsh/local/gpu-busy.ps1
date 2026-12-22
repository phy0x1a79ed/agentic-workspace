# Run by the gate through powershell.exe on capella's Windows side.
#   gpu-busy.ps1 -Luid 0x0000xxxx          exit 0 when the card is free, else print one reason and exit 1
#   gpu-busy.ps1 -List                     one line per adapter: luid, dedicated MiB, top process
#   gpu-busy.ps1 -Luid 0x... -Report       print the card's dedicated MiB in use and exit 0
# The card is busy when more than -MaxMiB of it is in use, or its 3D engine runs above -MaxUtil percent.
param([string]$Luid = "", [int]$MaxMiB = 1536, [int]$MaxUtil = 60, [switch]$List, [switch]$Report)

$mem = (Get-Counter '\GPU Process Memory(*)\Dedicated Usage' -ErrorAction SilentlyContinue).CounterSamples
$rows = foreach ($s in $mem) {
    if ($s.InstanceName -match '^pid_(\d+)_luid_(0x[0-9a-fA-F]+_0x[0-9a-fA-F]+)_') {
        [pscustomobject]@{ Pid = [int]$Matches[1]; Luid = $Matches[2]; MiB = [math]::Round($s.CookedValue / 1MB) }
    }
}
function Top($luid) {
    $rows | Where-Object { $_.Luid -eq $luid } | Sort-Object MiB -Descending | Select-Object -First 1
}
function Adapters {
    foreach ($a in (Get-Counter '\GPU Adapter Memory(*)\Dedicated Usage' -ErrorAction SilentlyContinue).CounterSamples) {
        if ($a.InstanceName -match '^luid_(0x[0-9a-fA-F]+_0x[0-9a-fA-F]+)_') {
            [pscustomobject]@{ Luid = $Matches[1]; MiB = [math]::Round($a.CookedValue / 1MB) }
        }
    }
}
function Name($p) { (Get-Process -Id $p -ErrorAction SilentlyContinue).ProcessName }

if ($List) {
    foreach ($a in Adapters) {
        $top = Top $a.Luid
        "{0} {1} MiB top: {2} ({3} MiB)" -f $a.Luid, $a.MiB, (Name $top.Pid), $top.MiB
    }
    exit 0
}

$total = (Adapters | Where-Object { $_.Luid -eq $Luid } | Select-Object -First 1).MiB
if ($Report) { "$total"; exit 0 }

$util = (Get-Counter "\GPU Engine(*luid_${Luid}*engtype_3D)\Utilization Percentage" -ErrorAction SilentlyContinue).CounterSamples |
    Measure-Object CookedValue -Sum
$pct = [math]::Round($util.Sum)
if ($total -gt $MaxMiB) {
    $top = Top $Luid
    "the card is in use: $(Name $top.Pid) holds $($top.MiB) MiB, $total MiB in all"
    exit 1
}
if ($pct -gt $MaxUtil) { "the card is in use: its 3D engine is at $pct percent"; exit 1 }
exit 0
