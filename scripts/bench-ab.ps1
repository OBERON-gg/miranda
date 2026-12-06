# A/B of two builds or two settings files, run back to back and ended by themselves
# (crates\miranda-gpu\src\bench.rs): each launch starts from the save, presses Enter every few seconds
# through the menus until the world is drawn, then stands still; the frame times of a fixed window
# after that moment are summed up in one log line, and the launch ends 5 seconds after the window.
#
#   scripts\bench-ab.ps1 -Game <game_scarlett_master.exe> -ExeA <miranda.exe> -ExeB <miranda.exe>
#                        [-SettingsA <file>] [-SettingsB <file>] [-Runs 3] [-Warmup 1]
#
# -Game          the title's executable (as `miranda play` takes it)
# -ExeA, -ExeB   the two miranda.exe builds; the same file twice compares two settings files. BOTH must
#                be builds that contain bench.rs (the switches below), the baseline too
# -SettingsA/B   lines NAME=value (blank lines and # comments are left out), given to the launch as
#                --set NAME=value: each side's own switches. Without -SettingsB the B side takes A's
#                (so that two builds are compared under the same settings). What F1 saved in your
#                miranda-settings.txt still applies under both sides, the same
# -Runs          counted launches per side (3)
# -Warmup        launches per side first that are not counted (1): a build's first run is slower
#                (the driver's cache of the program), and the order A B B A would put that on one side
# -Window        "<from>,<seconds>" after the world is drawn that the summary counts (30,120)
# -ExitAfter     seconds after the world is drawn that the launch ends (the window's end + 5)
# -KeysEvery     milliseconds between Enter presses until the world is drawn (3000)
# -PlayArgs      other arguments for `miranda play`, e.g. '--dlss','performance','--fps','30'
# -TimeoutMinutes  a launch that has not ended by itself by then is stopped and counts as failed (20)
# -OutDir        where the logs and results.csv are kept (%LOCALAPPDATA%\miranda\bench\<time>); `miranda play`
#                itself keeps only its last 10 logs
# -DryRun        print the schedule and the command of every launch; start nothing
# -SelfTest      check this script's own reading of lines and its medians; start nothing
#
# Nothing starts when this file is only read, dot-sourced or run with -DryRun or -SelfTest. A real run
# starts the GAME in a window many times (about 3 to 4 minutes each, the exit time included, plus the
# load): leave the PC alone meanwhile, and run it from a normal window, not as administrator.
#
# Every launch also gets MIRANDA_WARMUP_RESTART=0 (a new exe's first start would otherwise end itself and
# start the game again in a new window, which this script cannot follow) and the keys, exit and window
# switches:  MIRANDA_KEYS_UNTIL_WORLD=enter:<KeysEvery>  MIRANDA_EXIT_AFTER_WORLD_S=<ExitAfter>
# MIRANDA_BENCH_WINDOW=<Window>.  The save must be the one the title continues from at its first menu.
[CmdletBinding()]
param(
    [string]$Game,
    [string]$ExeA,
    [string]$ExeB,
    [string]$SettingsA,
    [string]$SettingsB,
    [int]$Runs = 3,
    [int]$Warmup = 1,
    [string]$Window = '30,120',
    [double]$ExitAfter = 0,
    [int]$KeysEvery = 3000,
    [string[]]$PlayArgs = @(),
    [int]$TimeoutMinutes = 20,
    [string]$OutDir,
    [switch]$DryRun,
    [switch]$SelfTest
)

$ErrorActionPreference = 'Stop'

# --- reading and arithmetic (what -SelfTest checks) --------------------------------------------------

# The order of launches: each side's warm-ups first (A then B), then the counted runs in pairs that
# alternate who goes first (A B, B A, A B ...), so a drift over the session does not favour one side.
function Get-Schedule([int]$Runs, [int]$Warmup) {
    $order = @()
    for ($i = 0; $i -lt $Warmup; $i++) {
        $order += [pscustomobject]@{ Side = 'A'; Run = 0; Counted = $false }
        $order += [pscustomobject]@{ Side = 'B'; Run = 0; Counted = $false }
    }
    $done = @{ A = 0; B = 0 }
    for ($i = 0; $i -lt $Runs; $i++) {
        $pair = if ($i % 2 -eq 0) { 'A', 'B' } else { 'B', 'A' }
        foreach ($side in $pair) {
            $done[$side]++
            $order += [pscustomobject]@{ Side = $side; Run = $done[$side]; Counted = $true }
        }
    }
    $order
}

function Get-Median([double[]]$Values) {
    if (-not $Values -or $Values.Count -eq 0) { return $null }
    $sorted = $Values | Sort-Object
    $n = $sorted.Count
    if ($n % 2 -eq 1) { return [double]$sorted[($n - 1) / 2] }
    ([double]$sorted[$n / 2 - 1] + [double]$sorted[$n / 2]) / 2
}

# The words of a "bench window summary" line (frames=.. median_ms=.. ...), as numbers; `$null`
# for a line that is not one. "complete" / "INCOMPLETE" says whether the whole window was seen.
function Read-Summary([string]$Line) {
    if ($Line -notmatch 'bench window summary: (world\+\S+) (complete|INCOMPLETE)\b.*?: (frames=.*)$') { return $null }
    $row = [ordered]@{ Window = $Matches[1]; Complete = ($Matches[2] -eq 'complete') }
    foreach ($word in $Matches[3] -split '\s+') {
        if ($word -match '^([a-z0-9_]+)=([-0-9.]+)$') { $row[$Matches[1]] = [double]::Parse($Matches[2], [Globalization.CultureInfo]::InvariantCulture) }
    }
    [pscustomobject]$row
}

# NAME=value lines of a settings file, as the `--set` arguments of a launch.
function Read-Settings([string]$Path) {
    if (-not $Path) { return @() }
    $lines = Get-Content -LiteralPath $Path
    foreach ($line in $lines) {
        $text = $line.Trim()
        if (-not $text -or $text.StartsWith('#')) { continue }
        if ($text -notmatch '^(MIRANDA_[A-Z0-9_]+)\s*=\s*(.*)$') { throw "${Path}: not NAME=value: $line" }
        '--set'; "$($Matches[1])=$($Matches[2].Trim())"
    }
}

# One argument as a command line holds it (Start-Process joins its list with spaces and quotes nothing).
function Format-Arg([string]$Arg) {
    if ($Arg -match '[\s"]') { '"' + ($Arg -replace '"', '\"') + '"' } else { $Arg }
}

$columns = 'frames', 'median_ms', 'mean_ms', 'p95_ms', 'p99_ms', 'over50_pct', 'over100_pct', 'longest_ms'

if ($SelfTest) {
    $fail = 0
    function Check([string]$What, $Got, $Want) {
        if ("$Got" -ne "$Want") { Write-Host "FAIL $What : got '$Got', wanted '$Want'"; $script:fail++ }
    }
    Check 'median odd' (Get-Median 3, 1, 2) 2
    Check 'median even' (Get-Median 4, 1, 2, 3) 2.5
    Check 'median none' (Get-Median @()) ''
    Check 'schedule' ((Get-Schedule 3 1 | ForEach-Object { "$($_.Side)$($_.Run)$(if ($_.Counted) { '' } else { 'w' })" }) -join ' ') 'A0w B0w A1 B1 B2 A2 A3 B3'
    Check 'schedule no warm-up' ((Get-Schedule 2 0 | ForEach-Object { "$($_.Side)$($_.Run)" }) -join ' ') 'A1 B1 B2 A2'
    $line = '2026-12-06T01:00:00.1Z  INFO miranda_gpu::bench: bench window summary: world+30s..world+150s complete: frames=3612 median_ms=33.21 mean_ms=33.50 p95_ms=36.10 p99_ms=41.00 over50_pct=0.03 over100_pct=0.00 longest_ms=88.4'
    $s = Read-Summary $line
    Check 'summary frames' $s.frames 3612
    Check 'summary median' $s.median_ms 33.21
    Check 'summary longest' $s.longest_ms 88.4
    Check 'summary complete' $s.Complete $true
    Check 'summary incomplete' (Read-Summary ($line -replace ' complete:', ' INCOMPLETE (the run ended inside the window):')).Complete $false
    Check 'summary of no frames' (Read-Summary 'bench window summary: world+30s..world+150s complete: no frames') ''
    Check 'summary of other lines' (Read-Summary 'frame times: 1109 frames, median 0.5 ms') ''
    Check 'quote plain' (Format-Arg 'a=b') 'a=b'
    Check 'quote space' (Format-Arg 'C:\Program Files\x') '"C:\Program Files\x"'
    $tmp = Join-Path ([IO.Path]::GetTempPath()) "bench-ab-selftest-$PID.txt"
    "# comment`n`nMIRANDA_X=1`n MIRANDA_Y = a b " | Set-Content -LiteralPath $tmp
    Check 'settings' ((Read-Settings $tmp) -join '|') '--set|MIRANDA_X=1|--set|MIRANDA_Y=a b'
    Remove-Item -LiteralPath $tmp
    if ($fail) { Write-Host "$fail check(s) failed"; exit 1 }
    Write-Host 'bench-ab self-test: all checks passed'
    exit 0
}

# Dot-sourced (to use the functions above): nothing more happens.
if ($MyInvocation.InvocationName -eq '.') { return }

# --- the run -----------------------------------------------------------------------------------------

foreach ($need in 'Game', 'ExeA') {
    if (-not (Get-Variable $need -ValueOnly)) { throw "-$need is needed (see the top of this file, or Get-Help)" }
}
if (-not $ExeB) { $ExeB = $ExeA }
if (-not $SettingsB) { $SettingsB = $SettingsA }
if ($Window -notmatch '^\s*(\d+(\.\d+)?)\s*,\s*(\d+(\.\d+)?)\s*$') { throw "-Window: expected <from seconds>,<seconds>, e.g. 30,120" }
$windowEnd = [double]$Matches[1] + [double]$Matches[3]
if ($ExitAfter -le 0) { $ExitAfter = $windowEnd + 5 }
if ($ExitAfter -le $windowEnd) { throw "-ExitAfter $ExitAfter ends the launch before the window ($Window) is over" }
if ($Runs -lt 1 -or $Warmup -lt 0) { throw '-Runs must be 1 or more and -Warmup 0 or more' }

$exes = @{ A = $ExeA; B = $ExeB }
$settingsFiles = @{ A = $SettingsA; B = $SettingsB }
if (-not $DryRun) {
    foreach ($path in @($Game) + $exes.Values + @($settingsFiles.Values | Where-Object { $_ })) {
        if (-not (Test-Path -LiteralPath $path)) { throw "No $path." }
    }
}
$given = @{}
foreach ($side in 'A', 'B') { $given[$side] = @(Read-Settings $settingsFiles[$side]) }
if ($DryRun -and -not $Game) { $Game = '<game_scarlett_master.exe>' }

# (The old folder, %LOCALAPPDATA%\victory, is used until miranda.exe has started once and moved it.)
$base = if ($env:MIRANDA_HOME) { $env:MIRANDA_HOME } elseif ($env:VICTORY_HOME) { $env:VICTORY_HOME } elseif (-not (Test-Path (Join-Path $env:LOCALAPPDATA 'miranda')) -and (Test-Path (Join-Path $env:LOCALAPPDATA 'victory'))) { Join-Path $env:LOCALAPPDATA 'victory' } else { Join-Path $env:LOCALAPPDATA 'miranda' }
$logs = Join-Path $base 'logs'
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
if (-not $OutDir) { $OutDir = Join-Path $base "bench\$stamp" }

$schedule = Get-Schedule $Runs $Warmup
$ours = @(
    '--set', "MIRANDA_WARMUP_RESTART=0", '--set', "MIRANDA_KEYS_UNTIL_WORLD=enter:$KeysEvery",
    '--set', "MIRANDA_EXIT_AFTER_WORLD_S=$ExitAfter", '--set', "MIRANDA_BENCH_WINDOW=$Window"
)
function Get-LaunchArgs([string]$Side) {
    # Ours last: nothing in a settings file may take the keys, the exit or the window away.
    $list = @('play', $Game) + $PlayArgs + $given[$Side] + $ours
    ,@($list | ForEach-Object { Format-Arg $_ })
}

Write-Host "Schedule ($($schedule.Count) launches): $(($schedule | ForEach-Object { "$($_.Side)$(if ($_.Counted) { $_.Run } else { ' (warm-up)' })" }) -join ', ')"
foreach ($side in 'A', 'B') { Write-Host "  $side = $($exes[$side])  settings: $(if ($settingsFiles[$side]) { $settingsFiles[$side] } else { '(none)' })" }
if ($DryRun) {
    $k = 0
    foreach ($item in $schedule) {
        $k++
        Write-Host "  [$k] $($item.Side)$(if ($item.Counted) { $item.Run } else { '-warmup' }): $($exes[$item.Side]) $((Get-LaunchArgs $item.Side) -join ' ')"
    }
    Write-Host 'Dry run: nothing started.'
    return
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Write-Host "Logs and results.csv: $OutDir"
$results = @()
$n = 0
foreach ($item in $schedule) {
    $n++
    $label = "$($item.Side)$(if ($item.Counted) { $item.Run } else { '-warmup' })"
    Write-Host "[$n/$($schedule.Count)] $label ..." -NoNewline
    $began = Get-Date
    $process = Start-Process -FilePath $exes[$item.Side] -ArgumentList (Get-LaunchArgs $item.Side) -PassThru -NoNewWindow
    $null = $process.Handle   # (kept, so that ExitCode can be read after the exit)
    $ended = $process.WaitForExit($TimeoutMinutes * 60 * 1000)
    if (-not $ended) { & taskkill.exe /T /F /PID $process.Id | Out-Null }
    # The process is gone; its log is the newest one made since it began (a launch that fails at once
    # makes none, and then has no summary rather than the last launch's).
    $log = Get-ChildItem -LiteralPath $logs -Filter '*play-*.log' -ErrorAction SilentlyContinue |
        Where-Object { $_.CreationTime -ge $began.AddSeconds(-1) } | Sort-Object CreationTime | Select-Object -Last 1
    $summary = $null; $world = ''
    if ($log) {
        Copy-Item -LiteralPath $log.FullName -Destination (Join-Path $OutDir "$n-$label.log")
        $found = Select-String -LiteralPath $log.FullName -Pattern 'bench window summary:' | Select-Object -Last 1
        if ($found) { $summary = Read-Summary $found.Line }
        $w = Select-String -LiteralPath $log.FullName -Pattern 'world drawn:' | Select-Object -First 1
        if ($w) { $world = ($w.Line -replace '^.*world drawn: frame (\d+) of the run, ([0-9.]+) s after.*$', 'frame $1 at $2 s') }
    }
    $status = if (-not $ended) { 'TIMEOUT' } elseif (-not $summary) { 'NO SUMMARY' } elseif (-not $summary.Complete) { 'INCOMPLETE' } else { 'ok' }
    Write-Host " $status$(if ($world) { " (world: $world)" })"
    $row = [ordered]@{ Order = $n; Side = $item.Side; Run = $item.Run; Counted = $item.Counted; Status = $status; World = $world }
    foreach ($c in $columns) { $row[$c] = if ($summary -and $summary.PSObject.Properties[$c]) { $summary.$c } else { $null } }
    $results += [pscustomobject]$row
}
$results | Export-Csv -NoTypeInformation -WarningAction SilentlyContinue -LiteralPath (Join-Path $OutDir 'results.csv')

Write-Host ''
Write-Host 'Every launch (warm-ups are not counted):'
$results | Format-Table Order, Side, Run, Counted, Status, frames, median_ms, mean_ms, p95_ms, p99_ms, over50_pct, over100_pct, longest_ms -AutoSize

# Per side: the median over its counted, whole runs of each column, and how far apart those runs were.
$medians = @{}
foreach ($side in 'A', 'B') {
    $good = @($results | Where-Object { $_.Side -eq $side -and $_.Counted -and $_.Status -eq 'ok' })
    $medians[$side] = [ordered]@{ Side = $side; Runs = $good.Count }
    foreach ($c in $columns) { $medians[$side][$c] = Get-Median ([double[]]@($good | ForEach-Object { $_.$c })) }
    $spread = $null
    if ($good.Count -gt 1) { $m = $good | ForEach-Object { $_.median_ms }; $spread = ($m | Measure-Object -Maximum).Maximum - ($m | Measure-Object -Minimum).Minimum }
    $medians[$side]['spread_of_median_ms'] = $spread
}
Write-Host 'Median over the counted runs of each side (spread: largest minus smallest median_ms of its runs):'
$medians.A, $medians.B | ForEach-Object { [pscustomobject]$_ } |
    Format-Table Side, Runs, frames, median_ms, mean_ms, p95_ms, p99_ms, over50_pct, over100_pct, longest_ms, spread_of_median_ms -AutoSize
if ($medians.A.Runs -gt 0 -and $medians.B.Runs -gt 0) {
    $d = ($medians.B.median_ms - $medians.A.median_ms); $dm = ($medians.B.mean_ms - $medians.A.mean_ms)
    Write-Host ("B minus A: median {0:+0.00;-0.00} ms, mean {1:+0.00;-0.00} ms ({2:+0.0;-0.0} % of A's mean). Negative: B is faster." -f $d, $dm, (100 * $dm / $medians.A.mean_ms))
    Write-Host 'Read it against the runs of one side: a difference inside the spread above is noise.'
}
$bad = @($results | Where-Object { $_.Status -ne 'ok' })
if ($bad.Count) { Write-Host "$($bad.Count) launch(es) did not give a whole summary (see Status; the logs are in $OutDir)." }
