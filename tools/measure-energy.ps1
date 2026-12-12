# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  Mesure les cibles souples de Veloquin (phase P4, énergie) sous Windows.

.DESCRIPTION
  Lance Veloquin plusieurs fois sur des pages de test locales, à côté de ce
  script, et mesure :

  - le temps de démarrage, jusqu'à l'apparition de la fenêtre ;
  - la mémoire (plage de travail = RSS, et mémoire privée) sur une page
    vierge et sur une page de texte statique ;
  - le processeur et la carte graphique au repos sur la page de texte
    (rendu à la demande : tout doit être proche de 0 %) ;
  - la mise en veille d'une page animée quand la fenêtre est réduite :
    nombre de minuteurs JS par seconde (environ 100 visible, 1 réduite) et
    processeur.

  Les cibles souples viennent des specs. Un dépassement est signalé, sans
  faire échouer le script. Fermer les autres programmes lourds pendant la
  mesure. Le premier lancement télécharge les listes de filtres : lancer
  Veloquin une fois avant.

  Avec -Journal, Veloquin écrit son journal de diagnostic (tours de boucle,
  dessins, veille) dans energy-journal.txt, à côté de ce script.

.EXAMPLE
  .\measure-energy.ps1 -Exe ..\veloquin.exe
  .\measure-energy.ps1 -Exe ..\veloquin.exe -Seconds 30 -Journal
#>
param(
    # Chemin de veloquin.exe.
    [string]$Exe = "..\veloquin.exe",
    # Durée de chaque mesure du processeur, en secondes.
    [int]$Seconds = 20,
    # Attente après l'ouverture d'une page, avant de mesurer.
    [int]$Settle = 8,
    # Journal de diagnostic de Veloquin dans energy-journal.txt.
    [switch]$Journal
)

$ErrorActionPreference = "Stop"
$exePath = (Resolve-Path $Exe).Path
$cores = [Environment]::ProcessorCount
$version = (Get-Item $exePath).VersionInfo.ProductVersion
$journalPath = Join-Path $PSScriptRoot "energy-journal.txt"
if ($Journal) {
    $env:RUST_LOG = "veloquin=debug"
    Remove-Item $journalPath -ErrorAction SilentlyContinue
}

Add-Type -Namespace Veloquin -Name User32 -MemberDefinition @"
[DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr hWnd, int nCmdShow);
[DllImport("user32.dll")] public static extern bool IsIconic(System.IntPtr hWnd);
"@
$SW_MINIMIZE = 6
$SW_RESTORE = 9

function Page-Url([string]$name) {
    ([System.Uri](Resolve-Path (Join-Path $PSScriptRoot $name)).Path).AbsoluteUri
}

# Lance Veloquin sur une page ; rend le processus et le temps jusqu'à la
# fenêtre, en millisecondes.
function Start-Veloquin([string]$url) {
    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    if ($Journal) {
        # Une session par fichier : on garde la dernière (page animée).
        $process = Start-Process -FilePath $exePath -ArgumentList "`"$url`"" -PassThru `
            -RedirectStandardError $journalPath
    } else {
        $process = Start-Process -FilePath $exePath -ArgumentList "`"$url`"" -PassThru
    }
    while ($process.MainWindowHandle -eq 0 -and $watch.ElapsedMilliseconds -lt 30000) {
        Start-Sleep -Milliseconds 10
        $process.Refresh()
    }
    $watch.Stop()
    if ($process.MainWindowHandle -eq 0) { throw "La fenêtre de Veloquin n'est pas apparue." }
    return @{ Process = $process; StartupMs = $watch.ElapsedMilliseconds }
}

function Stop-Veloquin($process) {
    $null = $process.CloseMainWindow()
    if (-not $process.WaitForExit(15000)) { $process.Kill() }
}

# Processeur moyen sur $Seconds, en % d'un cœur, et carte graphique (moteur
# 3D) si Windows expose ses compteurs. Lus par WMI : les noms des compteurs
# de performance sont traduits selon la langue de Windows, pas ceux de WMI.
function Measure-Load($process) {
    $process.Refresh()
    $cpuStart = $process.TotalProcessorTime
    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    $gpuSamples = @()
    $filter = "Name LIKE 'pid_$($process.Id)_%engtype_3D'"
    while ($watch.Elapsed.TotalSeconds -lt $Seconds) {
        try {
            $rows = Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine `
                -Filter $filter -ErrorAction Stop
            if ($rows) { $gpuSamples += ($rows | Measure-Object UtilizationPercentage -Sum).Sum }
        } catch { }
        Start-Sleep -Seconds 1
    }
    $process.Refresh()
    $cpu = ($process.TotalProcessorTime - $cpuStart).TotalMilliseconds / $watch.ElapsedMilliseconds * 100
    $gpu = if ($gpuSamples.Count -gt 0) { ($gpuSamples | Measure-Object -Average).Average } else { $null }
    return @{ Cpu = $cpu; Gpu = $gpu }
}

function Mb([long]$bytes) { [math]::Round($bytes / 1MB) }

# Nombre de minuteurs JS par seconde, lu dans le titre de la fenêtre
# (« minuteurs N/s · Veloquin », mis à jour par energy-busy.html).
function Timer-Rate($process) {
    $process.Refresh()
    if ($process.MainWindowTitle -match "minuteurs (\d+)/s") { [int]$Matches[1] } else { $null }
}

$results = New-Object System.Collections.ArrayList
function Add-Result([string]$name, $value, [string]$unit, [string]$target, [bool]$ok) {
    $verdict = if ($null -eq $value) { "non mesuré" } elseif ($ok) { "OK" } else { "au-dessus" }
    $null = $results.Add([pscustomobject]@{
        Mesure = $name; Valeur = if ($null -eq $value) { "-" } else { "$value $unit" }
        Cible = $target; Verdict = $verdict
    })
}

Write-Host "Veloquin $version : $exePath ($cores cœurs logiques)"
if (-not $version -or [version]($version -replace '[^0-9.].*$', '') -lt [version]"0.7.0") {
    Write-Warning "Cet exécutable n'est pas la 0.7.0 ou plus récente : la veille de la page n'y existe pas. Vérifier le chemin donné à -Exe."
}

# 1. Démarrage et page vierge.
Write-Host "Page vierge..."
$run = Start-Veloquin (Page-Url "energy-blank.html")
Start-Sleep -Seconds $Settle
$run.Process.Refresh()
$blankRss = Mb $run.Process.WorkingSet64
$blankPrivate = Mb $run.Process.PrivateMemorySize64
Stop-Veloquin $run.Process
Add-Result "Démarrage (fenêtre)" $run.StartupMs "ms" "< 800 ms" ($run.StartupMs -lt 800)
Add-Result "RAM page vierge (RSS)" $blankRss "Mo" "~80 Mo" ($blankRss -le 100)
Add-Result "RAM page vierge (privée)" $blankPrivate "Mo" "-" $true

# 2. Page de texte statique : RAM et repos.
Write-Host "Page de texte, $Seconds s de repos..."
$run = Start-Veloquin (Page-Url "energy-text.html")
Start-Sleep -Seconds $Settle
$idle = Measure-Load $run.Process
$run.Process.Refresh()
$textRss = Mb $run.Process.WorkingSet64
$textPeak = Mb $run.Process.PeakWorkingSet64
Stop-Veloquin $run.Process
Add-Result "RAM page de texte (RSS)" $textRss "Mo" "< 150 Mo" ($textRss -lt 150)
Add-Result "RAM page de texte (pic)" $textPeak "Mo" "-" $true
Add-Result "Processeur au repos" ([math]::Round($idle.Cpu, 2)) "%" "~0 %" ($idle.Cpu -lt 1)
$gpuIdle = if ($null -ne $idle.Gpu) { [math]::Round($idle.Gpu, 2) } else { $null }
Add-Result "Carte graphique au repos" $gpuIdle "%" "0 %" ($null -ne $gpuIdle -and $gpuIdle -lt 1)

# 3. Page animée, visible puis fenêtre réduite.
Write-Host "Page animée, visible puis réduite ($Seconds s chacune)..."
$run = Start-Veloquin (Page-Url "energy-busy.html")
Start-Sleep -Seconds $Settle
$visible = Measure-Load $run.Process
$visibleTimers = Timer-Rate $run.Process
$null = [Veloquin.User32]::ShowWindow($run.Process.MainWindowHandle, $SW_MINIMIZE)
Start-Sleep -Seconds 3
# La fenêtre est-elle vraiment réduite ? Sinon la mesure suivante ne dit
# rien de la veille.
$iconic = [Veloquin.User32]::IsIconic($run.Process.MainWindowHandle)
$minimized = Measure-Load $run.Process
$minimizedTimers = Timer-Rate $run.Process
$null = [Veloquin.User32]::ShowWindow($run.Process.MainWindowHandle, $SW_RESTORE)
Start-Sleep -Seconds 3
$restoredTimers = Timer-Rate $run.Process
Stop-Veloquin $run.Process
Add-Result "Page animée visible : minuteurs" $visibleTimers "/s" "~100/s" ($null -ne $visibleTimers -and $visibleTimers -gt 50)
Add-Result "Page animée visible : processeur" ([math]::Round($visible.Cpu, 1)) "%" "-" $true
Add-Result "Fenêtre vraiment réduite" $(if ($iconic) { "oui" } else { "non" }) "" "oui" $iconic
Add-Result "Fenêtre réduite : minuteurs" $minimizedTimers "/s" "<= 1/s" ($null -ne $minimizedTimers -and $minimizedTimers -le 1)
Add-Result "Fenêtre réduite : processeur" ([math]::Round($minimized.Cpu, 2)) "%" "~0 %" ($minimized.Cpu -lt 1)
$gpuMin = if ($null -ne $minimized.Gpu) { [math]::Round($minimized.Gpu, 2) } else { $null }
Add-Result "Fenêtre réduite : carte graphique" $gpuMin "%" "0 %" ($null -ne $gpuMin -and $gpuMin -lt 1)
Add-Result "Fenêtre restaurée : minuteurs" $restoredTimers "/s" "~100/s" ($null -ne $restoredTimers -and $restoredTimers -gt 50)

$results | Format-Table -AutoSize
Write-Host "Veloquin $version. Processeur en % d'un cœur. Copier ce tableau dans la PR pour garder la trace des mesures."
if ($Journal) { Write-Host "Journal de la page animée : $journalPath" }
