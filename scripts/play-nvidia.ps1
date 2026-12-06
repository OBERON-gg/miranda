# Starts your own copy of the title on Miranda with the settings tested on an RTX 4070 SUPER (Series X profile,
# 2560x1440 output, DLSS Quality when NVIDIA Streamline is set up).
#
#   .\scripts\play-nvidia.ps1 -Exe 'D:\MyDump\game_scarlett_master.exe'
#   .\scripts\play-nvidia.ps1 -Exe ... -Dlss off            the title's own upscaling, no DLSS
#   .\scripts\play-nvidia.ps1 -Exe ... -Dlss balanced -FrameGen
#   .\scripts\play-nvidia.ps1 -Exe ... -SeriesS             Series S profile (1280x720 inside, faster, softer)
#   .\scripts\play-nvidia.ps1 -Exe ... -Build diag          diagnostics build (slower; captures, timelines)
#   .\scripts\play-nvidia.ps1 -Exe ... -Build dist          release build with link-time optimisation (a 2.5-minute build)
#   .\scripts\play-nvidia.ps1 -Exe ... -More @{MIRANDA_AMBIENT_SPECULAR='0'}   add or override switches
#
# In the game, F1 opens a settings menu (arrow keys pick and change, Enter does it). What it saves goes to
# miranda-settings.txt in the repository's folder and is applied here at every start, over the options above;
# delete that file to go back to them.
#
# Build first (README). Run from a normal window, not as administrator. Each run writes a log to
# %LOCALAPPDATA%\miranda\logs. Every MIRANDA_... switch is described in a comment where the code reads it.
param(
    [Parameter(Mandatory)][string]$Exe,
    [ValidateSet('diag', 'release', 'dist')][string]$Build = 'release',
    [switch]$SeriesS,
    # 1440: output and scene 2560x1440 (Series X, the image is patched); 1080to1440: scene 1920x1080 upscaled by
    # the title; 4k: the stock Series X output (3840x2160).
    [ValidateSet('1440', '1080to1440', '4k')][string]$Res = '1440',
    # DLSS Super Resolution in place of the title's upscaling; needs NVIDIA Streamline (README).
    [ValidateSet('off', 'dlaa', 'quality', 'balanced', 'performance')][string]$Dlss = 'quality',
    # DLSS Frame Generation (RTX 40 or later, hardware-accelerated GPU scheduling on); needs DLSS.
    [switch]$FrameGen,
    # Frames shown for each one rendered with -FrameGen: 2 to 6 (more than 2 needs an RTX 50; the layer asks the
    # driver how many this card does and gives no more).
    [ValidateRange(2, 6)][int]$FrameGenX = 2,
    # Frame generation is made ready at every start with Streamline, on or off, so that the F1 menu switches it
    # and changes its amount while playing. Only with -FrameGenReady now: ready but off, Streamline's swap chain
    # held this PC's frames at 14 a second (20 without), so frame generation off is off unless asked.
    [switch]$FrameGenReady,
    # (The default now; still taken.)
    [switch]$NoFrameGenReady,
    # Which frame generation: auto (DLSS Frame Generation where it runs, else AMD's FSR 3), dlss, or fsr (FSR 3
    # even on an RTX 40/50; 2X only). FSR 3 needs AMD's FidelityFX DLLs (MIRANDA_FIDELITYFX_DIR, else
    # amd-sdk\FidelityFX\bin here, where Get-AMD-FSR.cmd puts them) and, on Series X, DLSS for the upscaling (the title's own takes Series S sizes).
    [ValidateSet('auto', 'dlss', 'fsr')][string]$FgType = 'auto',
    # Frames begin every 1/Fps s whatever the title asks (it asks 1/30). 1000, the default: no cap, a frame
    # begins as soon as the last is done. 30: the title's own rate.
    [ValidateRange(1, 1000)][int]$Fps = 1000,
    # -Fps also gives the title its own frame rate (MIRANDA_FRAME_INTERVAL_MS), so that its simulation steps by the
    # time that passed: with only our clock faster, each frame still moved game time 1/30 s and above 30 fps the game
    # ran fast. -FixedStep: our clock alone (MIRANDA_FRAME_INTERVAL_US), as before.
    [switch]$FixedStep,
    # Every shader and the loading pipelines made first (`miranda preload`), then the game; the F1 menu's
    # PRELOAD SHADERS starts this again with it.
    [switch]$Preload,
    [hashtable]$More = @{}
)
$repo = Split-Path $PSScriptRoot -Parent
# The F1 menu's "PRELOAD SHADERS" restarts this with -Preload (and MIRANDA_PRELOAD=1, read here before the
# switches below are cleared).
$preload = $Preload -or $env:MIRANDA_PRELOAD -eq '1'
# What the F1 menu saved: its own choices (MIRANDA_MENU_...) stand in for this script's options, and its
# switches go over the settings below. An empty value unsets a switch.
$menuFile = Join-Path $repo 'miranda-settings.txt'
# (victory-settings.txt, the name before the rename, is read while the new file is missing; the menu saves the new one.)
$readFile = if (Test-Path -LiteralPath $menuFile) { $menuFile } else { Join-Path $repo 'victory-settings.txt' }
$menu = [ordered]@{}
if (Test-Path -LiteralPath $readFile) {
    foreach ($line in Get-Content -LiteralPath $readFile) {
        if ($line -match '^\s*((?:MIRANDA|VICTORY)_[A-Z0-9_]+)\s*=(.*)$') { $menu[($Matches[1] -replace '^VICTORY_', 'MIRANDA_')] = $Matches[2].Trim() }
    }
}
$fpsWanted = $Fps
if ($menu.Contains('MIRANDA_MENU_CONSOLE')) { $SeriesS = $menu['MIRANDA_MENU_CONSOLE'] -eq 'series-s' }
if ($menu['MIRANDA_MENU_RES'] -in '1440', '1080to1440', '4k') { $Res = $menu['MIRANDA_MENU_RES'] }
if ($menu['MIRANDA_MENU_DLSS'] -in 'off', 'dlaa', 'quality', 'balanced', 'performance') { $Dlss = $menu['MIRANDA_MENU_DLSS'] }
$timesWanted = $FrameGenX
if ($menu.Contains('MIRANDA_MENU_FRAMEGEN')) {
    # 0: off; 2 to 6: that many frames shown for each one rendered (1, from an older file: 2).
    $FrameGen = $menu['MIRANDA_MENU_FRAMEGEN'] -match '^[1-6]$'
    if ($menu['MIRANDA_MENU_FRAMEGEN'] -match '^[2-6]$') { $timesWanted = [int]$menu['MIRANDA_MENU_FRAMEGEN'] }
}
if ($menu['MIRANDA_MENU_FG_TYPE'] -in 'auto', 'dlss', 'fsr') { $FgType = $menu['MIRANDA_MENU_FG_TYPE'] }
if ($menu['MIRANDA_MENU_FPS'] -match '^\d+$' -and [int]$menu['MIRANDA_MENU_FPS'] -ge 1 -and [int]$menu['MIRANDA_MENU_FPS'] -le 1000) { $fpsWanted = [int]$menu['MIRANDA_MENU_FPS'] }
$settings = @{
    # Submission and copy machinery
    MIRANDA_THIN = '1'; MIRANDA_JOIN_PARTS = '8'; MIRANDA_RELAY = '2'; MIRANDA_RELAY_COPY = '1'; MIRANDA_WIDE_BACK = '1'
    MIRANDA_CARD_REHASH_RUNS = '1'; MIRANDA_JOIN_COPIES = '1'; MIRANDA_CARD_STEPS = '2'
    # Not MIRANDA_CARD_AWAKE (a compute job kept running between submissions): slower in the game, 17.4 fps against
    # 19.0 on an RTX 4070 Ti SUPER, and it held a menu back (#771). -More @{MIRANDA_CARD_AWAKE='1'} turns it on.
    MIRANDA_CARD_BUFFERS_MIN_KB = '64'; MIRANDA_INDIRECT_WINDOW = '1'; MIRANDA_INDIRECT_BATCH = '2'
    MIRANDA_UPLOAD_AHEAD = '1'; MIRANDA_SHOW_AFTER = '1'; MIRANDA_MAP_THREADS = '1'
    # Shader writes into big write-combined copies stay on the card (-5 ms a frame)
    MIRANDA_WC_NO_BACK = '1'; MIRANDA_WC_NO_BACK_MIN_KB = '1024'
    # The title's page-mapping copies kept without Windows views (no cutscene freezes at scene cuts)
    MIRANDA_SOFT_VIEWS = 'copies'
    # Textures: pool with no blocks made ahead, 32 ms a pass, no catch-up, levels not on demand (sharp)
    MIRANDA_TEXTURE_POOL = '1'; MIRANDA_ALIAS_TARGETS = '0'; MIRANDA_PARTIAL_WRITTEN = '1'; MIRANDA_RIPE_BLOCKS = '0'; MIRANDA_TEXTURE_NO_WAIT = '1'; MIRANDA_TEXTURE_CATCHUP = '0'
    MIRANDA_TEXTURE_STAGE_MS = '32'; MIRANDA_LEVELS_ON_DEMAND = '0'
    MIRANDA_PRELUDE_UPLOADS = '1'; MIRANDA_SHOW_NEW_LATER = '1'; MIRANDA_POOL_SMALL = '0'; MIRANDA_TABLED_REREAD = '1'
    MIRANDA_QUEUE_HOST_TEXTURES = '0'
    # Descriptor heaps' records
    MIRANDA_HEAP_SYNC_FIRST = '1'; MIRANDA_SYNC_IN_PLACE = '1'; MIRANDA_SPANS_QUICK = '1'; MIRANDA_SYNC_FINE = '1'
    MIRANDA_HEAP_SYNC_AT_SUBMIT = '1'
    # Light without the title's ray tracing: an estimate of indirect light and of reflections
    MIRANDA_AMBIENT = '0.8'; MIRANDA_AMBIENT_AIR = '1.5'; MIRANDA_AMBIENT_SPECULAR = '1'
    # Pixel programs keep the console's early depth test
    MIRANDA_EARLY_DEPTH = '1'
    # 默认跳过人脸重定位和热浪；人脸重定位的新 Wave32 路径由 PLAY_FACES_FIX 启用。
    # Left out: the face-relocation compute and the heat-haze pass
    MIRANDA_LEAVE_OUT = '02384a60fda6f2d0,731a39171b568298'
    # Pipelines the title makes are written down, so `miranda warm` can make them ahead
    MIRANDA_PIPELINE_BOOK = '1'
    # Pipelines the library cannot hold are made again every start: 12 makers at normal priority and no slow limit
    # finish them before the world (38-46 s, not 170 s). Intro cutscene 18.5 -> 26-27 FPS, no half-second stalls.
    # The wait stays at 500 ms: at 50 ms a pass a face needs is dropped.
    MIRANDA_PIPELINE_LOWEST = '0'; MIRANDA_PIPELINE_WORKERS = '12'; MIRANDA_PIPELINE_SLOW = '0'
    # Memory stack (another fork): unused texture slots given back, old allocators taken anew, small buffers packed
    MIRANDA_SLOT_EVICT = '1'
    MIRANDA_ALLOCATOR_TRIM = '1'
    MIRANDA_BUDGET_PACK = '1'
    # The stream pool as 1 MB sections, free ones given back to Windows (about 2 GB more commit left)
    MIRANDA_POOL_RECYCLE = '1'; MIRANDA_POOL_DS_NOTICE = '1'
    # As `miranda.exe play` sets them (apps/miranda/src/play.rs): a frame's texture passes within 8 ms together,
    # helpers woken at each submission's start, the layer's threads a frame waits for above normal priority
    # (cutscene worst second 74.8 -> 63.8 ms)
    MIRANDA_TEXSPK_PASS_MS = '8'; MIRANDA_PASSES_HOT = '1'; MIRANDA_HELPER_PRIORITY = '1'
    # As play-framegen.ps1 sets it (another fork): fills behind a title copy at its place in a list kept in
    # order on the card, not refused and waited for (host/card_steps.rs, placed_order)
    MIRANDA_PLACED_ORDER = '1'
}
# Worker pools for 16/24+ logical CPUs, as play-framegen.ps1 sets them (another fork, RTX 4070 SUPER: heavy
# scenes +22-29 %); the defaults are sized for 8 threads.
$cpus = [Environment]::ProcessorCount
if ($cpus -ge 16) {
    $settings.MIRANDA_THIN_THREADS = '12'; $settings.MIRANDA_UNDER_THREADS = '8'
    $settings.MIRANDA_LAND_THREADS = if ($cpus -ge 24) { '8' } else { '6' }
}
if (-not $SeriesS) {
    if ($Res -eq '1440') { $settings.MIRANDA_NATIVE_1440P = '1' }
    elseif ($Res -eq '1080to1440') { $settings.MIRANDA_RENDER_1080P = '1' }
}
if ($Dlss -ne 'off') {
    # NVIDIA's files: where MIRANDA_STREAMLINE_DIR says, else where Get-NVIDIA-DLSS.cmd puts them.
    $sl = if ($env:MIRANDA_STREAMLINE_DIR) { $env:MIRANDA_STREAMLINE_DIR } else { Join-Path $repo 'nvidia-sdk\Streamline\bin\x64' }
    if (Test-Path (Join-Path $sl 'sl.interposer.dll')) {
        # Absolute: the title is started from the repository's folder, where a relative path is not found.
        $sl = (Resolve-Path -LiteralPath $sl).ProviderPath
        $settings.MIRANDA_DLSS = '1'; $settings.MIRANDA_DLSS_MODE = $Dlss; $settings.MIRANDA_STREAMLINE_DIR = $sl
        if ($FrameGen) { $settings.MIRANDA_FRAMEGEN = '1'; $settings.MIRANDA_FRAMEGEN_X = [string]$timesWanted }
        elseif ($FrameGenReady -and -not $NoFrameGenReady) { $settings.MIRANDA_FRAMEGEN = '1'; $settings.MIRANDA_FRAMEGEN_X = '0' }   # ready, off
        # Frame generation takes 1.5 to 2 GB of the card's memory, which the layer otherwise fills with textures up
        # to nine tenths of its budget (on a 12 GB card it then ran out: no generated frames). On from the start, it
        # is left a fifth of the budget; ready but off, a little less is held back.
        if ($settings.MIRANDA_FRAMEGEN -eq '1') {
            $settings.MIRANDA_TEXTURE_ROOM_PERCENT = if ($FrameGen -and $timesWanted -gt 2) { '74' } elseif ($FrameGen) { '80' } else { '86' }
        }
    } else {
        Write-Host "No NVIDIA files in ${sl}: running without DLSS and frame generation. Get-NVIDIA-DLSS.cmd in the"
        Write-Host "repository folder fetches them from NVIDIA once (about 70 MB); MIRANDA_STREAMLINE_DIR names another folder."
    }
}
# AMD FSR 3 frame generation: made ready as DLSS Frame Generation is (on, or ready and off for the F1 menu).
# auto: the layer uses it only where DLSS Frame Generation does not run; fsr: DLSS Frame Generation is not asked.
if ($FgType -ne 'dlss' -and ($FrameGen -or ($FrameGenReady -and -not $NoFrameGenReady))) {
    $fx = if ($env:MIRANDA_FIDELITYFX_DIR) { $env:MIRANDA_FIDELITYFX_DIR } else { Join-Path $repo 'amd-sdk\FidelityFX\bin' }
    if (Test-Path -LiteralPath $fx) { $fx = (Resolve-Path -LiteralPath $fx).ProviderPath }
    # Asked whatever is here: the layer checks the files and the card, and the start's notice (on the picture for
    # its first 30 s, and in this window) says what runs and why not. On Series X without DLSS it stays off: the
    # title's own upscaling, which it needs, takes the Series S sizes only.
    $settings.MIRANDA_FSR_FRAMEGEN = '1'; $settings.MIRANDA_FIDELITYFX_DIR = $fx
    if (-not (Test-Path (Join-Path $fx 'amd_fidelityfx_framegeneration_dx12.dll'))) {
        Write-Host "No AMD FSR 3 files in ${fx}: Get-AMD-FSR.cmd in the repository's folder fetches them from AMD (about"
        Write-Host '30 MB, once). Needed only on cards without DLSS frame generation, or with FSR 3 chosen in F1.'
    }
    if ($FgType -eq 'fsr') { $settings.Remove('MIRANDA_FRAMEGEN') }
    if (-not $settings.MIRANDA_FRAMEGEN_X) { $settings.MIRANDA_FRAMEGEN_X = if ($FrameGen) { [string]$timesWanted } else { '0' } }
    if (-not $settings.MIRANDA_TEXTURE_ROOM_PERCENT) { $settings.MIRANDA_TEXTURE_ROOM_PERCENT = if ($FrameGen) { '80' } else { '86' } }
}
if ($FixedStep) { $settings.MIRANDA_FRAME_INTERVAL_US = [string][int][math]::Round(1000000 / $fpsWanted) }
elseif ($fpsWanted -ge 1000) {
    # No wait of ours, and the title told 59 (not its "no limit", which halves a per-frame scale of its own):
    # real speed from 15 to 59 rendered frames a second, measured 0.985x at 30-36.
    $settings.MIRANDA_FRAME_INTERVAL_MS = '0'; $settings.MIRANDA_TITLE_FPS = '59'
}
else { $settings.MIRANDA_FRAME_INTERVAL_MS = ([math]::Round(1000 / $fpsWanted, 3)).ToString([Globalization.CultureInfo]::InvariantCulture) }
foreach ($k in $menu.Keys) {
    if ($k -like 'MIRANDA_MENU_*') { continue }
    if ($menu[$k]) { $settings[$k] = $menu[$k] } else { $settings.Remove($k) }
}
foreach ($k in $More.Keys) { $settings[$k] = $More[$k] }
$console = if ($SeriesS) { 'series-s' } else { 'series-x' }
# For the menu: what it shows as the current choices, where it saves, and how it starts the game again
# (-More is not carried over a restart from the menu).
$settings.MIRANDA_MENU_CONSOLE = $console
$settings.MIRANDA_MENU_RES = $Res
$settings.MIRANDA_MENU_DLSS = if ($settings.MIRANDA_DLSS -eq '1') { $Dlss } else { 'off' }
$settings.MIRANDA_MENU_FRAMEGEN = if ($settings.MIRANDA_FRAMEGEN -eq '1' -or $settings.MIRANDA_FSR_FRAMEGEN -eq '1') { [string]$settings.MIRANDA_FRAMEGEN_X } else { '0' }
$settings.MIRANDA_MENU_FG_TYPE = $FgType
$settings.MIRANDA_MENU_FPS = [string]$fpsWanted
$settings.MIRANDA_MENU_FILE = $menuFile
$settings.MIRANDA_MENU_PLAY = $MyInvocation.MyCommand.Path
$settings.MIRANDA_MENU_ARGS = "-Exe '$($Exe -replace "'", "''")' -Build $Build$(if ($FrameGenReady -and -not $NoFrameGenReady) { ' -FrameGenReady' })$(if ($FixedStep) { ' -FixedStep' })"

$miranda = Join-Path $repo "target\$Build\miranda.exe"
if (-not (Test-Path $miranda)) {
    # Not built yet: built here, once.
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Write-Host "No $miranda, and no cargo to build it with: install Rust (README), then start this again."; exit 1 }
    Write-Host 'Building the layer (a few minutes the first time) ...'
    Push-Location $repo
    try {
        if ($Build -eq 'diag') { cargo build --locked --profile diag -p miranda --features diagnostics }
        elseif ($Build -eq 'dist') { cargo build --locked --profile dist -p miranda }
        else { cargo build --release --locked -p miranda }
    } finally { Pop-Location }
    if (-not (Test-Path $miranda)) { Write-Host "The build did not make $miranda."; exit 1 }
}
if (-not (Test-Path -LiteralPath $Exe)) { Write-Host "No $Exe."; exit 1 }
# Absolute before the folder changes below: the title is started from the repository's folder, where a
# relative path would not be found (the check above looks from the folder the launcher was started in).
$Exe = (Resolve-Path -LiteralPath $Exe).ProviderPath
# Switches left over in this window are cleared; path settings stay (miranda.toml gives them otherwise).
$paths = 'MIRANDA_CONFIG', 'MIRANDA_GAME_DIR', 'MIRANDA_CACHE_DIR', 'MIRANDA_DATA_DIR', 'MIRANDA_STREAMLINE_DIR', 'MIRANDA_FIDELITYFX_DIR'
Get-ChildItem Env:MIRANDA_* -ErrorAction SilentlyContinue | Where-Object { $_.Name -notin $paths } | ForEach-Object { Remove-Item "Env:$($_.Name)" }
foreach ($k in $settings.Keys) { Set-Item "Env:$k" $settings[$k] }

# (The old folder, %LOCALAPPDATA%\victory, is used until miranda.exe has started once and moved it.)
$logs = Join-Path $(if ($env:MIRANDA_HOME) { $env:MIRANDA_HOME } elseif ($env:VICTORY_HOME) { $env:VICTORY_HOME } elseif (-not (Test-Path (Join-Path $env:LOCALAPPDATA 'miranda')) -and (Test-Path (Join-Path $env:LOCALAPPDATA 'victory'))) { Join-Path $env:LOCALAPPDATA 'victory' } else { Join-Path $env:LOCALAPPDATA 'miranda' }) 'logs'; New-Item -ItemType Directory -Force $logs | Out-Null
$log = Join-Path $logs ('miranda-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date))
$writer = [IO.StreamWriter]::new($log, $false, [Text.UTF8Encoding]::new($false)); $writer.AutoFlush = $true
$writer.WriteLine("# console=$console build=$Build preload=$preload switches: " + (($settings.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ' '))
Write-Host "Log: $log"
Push-Location $repo   # miranda.toml is read from here
try {
    if ($preload) {
        # With this start's switches (the translations depend on them); its lines go to the log too.
        Write-Host 'Preloading shaders before the game starts. This takes a while (see the lines below).'
        $began = Get-Date
        # (Split-Path -LiteralPath with -Parent: no such parameter set in Windows PowerShell 5.1.)
        & $miranda preload ([IO.Path]::GetDirectoryName($Exe)) 2>&1 | ForEach-Object { $line = "$_"; $writer.WriteLine("# preload: $line"); $line }
        $how = if ($LASTEXITCODE -eq 0) { 'done' } else { "ended with code $LASTEXITCODE" }
        $said = 'Preload {0} after {1:N1} min. Starting the game.' -f $how, ((Get-Date) - $began).TotalMinutes
        $writer.WriteLine("# $said"); Write-Host $said
    }
}
finally { Pop-Location }
Push-Location $repo
try { & $miranda run $Exe --console $console --execute 2>&1 | ForEach-Object { $line = "$_"; $writer.WriteLine($line); $line } }
finally { Pop-Location; $writer.Dispose() }
# What `miranda run` returned: a title that failed is a failed start for whoever called this script.
exit $LASTEXITCODE
