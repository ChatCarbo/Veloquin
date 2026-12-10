# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

<#
.SYNOPSIS
  Vérifie que Veloquin ne laisse aucune trace sur disque après fermeture (P5).

.DESCRIPTION
  Surveille le dossier de l'utilisateur (AppData compris) et le dossier
  temporaire pendant une session de Veloquin : lancement, chargement d'une
  page, attente, fermeture normale de la fenêtre. Puis classe chaque écriture :

  - autorisée et gardée : favoris, listes de filtres, dossier Téléchargements ;
  - autorisée pendant la session : cache HTTP de Servo et dossier de la
    WebView de secours, qui doivent avoir disparu après la fermeture ;
  - à examiner : tout le reste. D'autres programmes écrivent aussi pendant le
    test (OneDrive, antivirus, autre navigateur) : mieux vaut les fermer.

  Le test échoue (code de sortie 1) si le cache ou le dossier de la WebView
  restent après la fermeture, ou si un fichier qui ressemble à Veloquin ou à
  Servo reste ailleurs.

.EXAMPLE
  .\check-disk-writes.ps1 -Exe ..\veloquin.exe
  .\check-disk-writes.ps1 -Exe .\veloquin.exe -Url https://duckduckgo.com/?q=servo -Seconds 60
#>
param(
    # Chemin de veloquin.exe.
    [string]$Exe = ".\veloquin.exe",
    # Page à ouvrir. Par défaut, disk-test.html à côté de ce script (cookies,
    # localStorage, IndexedDB, CacheStorage), sinon DuckDuckGo.
    [string]$Url = "",
    # Durée de la session avant la fermeture, en secondes.
    [int]$Seconds = 30
)

$ErrorActionPreference = "Stop"

$exePath = (Resolve-Path $Exe).Path
if (-not $Url) {
    $page = Join-Path $PSScriptRoot "disk-test.html"
    if (Test-Path $page) {
        $Url = ([System.Uri](Resolve-Path $page).Path).AbsoluteUri
    } else {
        $Url = "https://duckduckgo.com/?q=veloquin"
    }
}

$local = Join-Path $env:LOCALAPPDATA "Veloquin"
$roaming = Join-Path $env:APPDATA "Veloquin"
$downloads = (New-Object -ComObject Shell.Application).NameSpace('shell:Downloads').Self.Path
$kept = @(
    (Join-Path $local "filters"),
    (Join-Path $roaming "bookmarks.vlqb"),
    $downloads
)
$sessionOnly = @(
    (Join-Path $local "cache"),
    (Join-Path $local "webview")
)

# Racines surveillées : le profil (AppData compris) et le dossier temporaire
# s'il est ailleurs.
$roots = @($env:USERPROFILE)
$temp = [System.IO.Path]::GetTempPath().TrimEnd('\')
if (-not $temp.StartsWith($env:USERPROFILE, [System.StringComparison]::OrdinalIgnoreCase)) {
    $roots += $temp
}

$events = [System.Collections.ArrayList]::Synchronized((New-Object System.Collections.ArrayList))
$watchers = @()
$subscriptions = @()
foreach ($root in $roots) {
    $watcher = New-Object System.IO.FileSystemWatcher $root
    $watcher.IncludeSubdirectories = $true
    $watcher.InternalBufferSize = 65536
    $watcher.NotifyFilter = [System.IO.NotifyFilters]'FileName, DirectoryName, LastWrite, Size'
    foreach ($kind in "Created", "Changed", "Renamed") {
        $subscriptions += Register-ObjectEvent -InputObject $watcher -EventName $kind -MessageData $events -Action {
            [void]$Event.MessageData.Add($Event.SourceEventArgs.FullPath)
        }
    }
    $watcher.EnableRaisingEvents = $true
    $watchers += $watcher
}

Write-Host "Veloquin : $exePath"
Write-Host "Page     : $Url"
Write-Host "Session de $Seconds s, puis fermeture normale de la fenêtre..."
$process = Start-Process -FilePath $exePath -ArgumentList "`"$Url`"" -PassThru
Start-Sleep -Seconds $Seconds
$process.Refresh()
if ($process.HasExited) {
    Write-Host "Veloquin s'est arrêté seul avant la fin (code $($process.ExitCode))." -ForegroundColor Red
} else {
    [void]$process.CloseMainWindow()
    if (-not $process.WaitForExit(20000)) {
        Write-Host "Veloquin ne s'est pas fermé en 20 s : arrêt forcé." -ForegroundColor Red
        $process.Kill()
    }
}
# Laisse le temps au ménage de fin et aux derniers événements d'arriver.
Start-Sleep -Seconds 3
foreach ($watcher in $watchers) { $watcher.EnableRaisingEvents = $false; $watcher.Dispose() }
foreach ($subscription in $subscriptions) { Unregister-Event -SourceIdentifier $subscription.Name }

function Test-Under([string]$path, [string[]]$prefixes) {
    foreach ($prefix in $prefixes) {
        if ($path.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)) { return $true }
    }
    return $false
}

$paths = $events | Sort-Object -Unique
$failed = $false
$others = @()
foreach ($path in $paths) {
    if (Test-Under $path $kept) { continue }
    if (Test-Under $path $sessionOnly) { continue }
    if ($path.StartsWith($local, [System.StringComparison]::OrdinalIgnoreCase) -or
        $path.StartsWith($roaming, [System.StringComparison]::OrdinalIgnoreCase)) {
        # Le dossier Veloquin lui-même (parent des dossiers autorisés).
        if ($path -eq $local -or $path -eq $roaming) { continue }
    }
    $others += $path
}

Write-Host ""
Write-Host "Dossiers de session (doivent avoir disparu) :"
foreach ($dir in $sessionOnly) {
    if (Test-Path $dir) {
        Write-Host "  RESTE   $dir" -ForegroundColor Red
        $failed = $true
    } else {
        Write-Host "  effacé  $dir" -ForegroundColor Green
    }
}

Write-Host ""
if ($others.Count -eq 0) {
    Write-Host "Aucune autre écriture pendant la session." -ForegroundColor Green
} else {
    Write-Host "Autres écritures pendant la session ($($others.Count)), à examiner :"
    foreach ($path in $others) {
        $exists = Test-Path -LiteralPath $path
        $suspect = $path -match '(?i)veloquin|servo|clientstorage|cachestorage|indexeddb|cookie|\.sqlite'
        $state = if ($exists) { "reste " } else { "effacé" }
        if ($suspect -and $exists) {
            Write-Host "  $state  $path" -ForegroundColor Red
            $failed = $true
        } elseif ($suspect) {
            Write-Host "  $state  $path" -ForegroundColor Yellow
        } else {
            Write-Host "  $state  $path"
        }
    }
}

Write-Host ""
if ($failed) {
    Write-Host "ÉCHEC : Veloquin a laissé des traces (lignes en rouge)." -ForegroundColor Red
    exit 1
}
Write-Host "OK : aucune trace de Veloquin hors des exceptions prévues." -ForegroundColor Green
exit 0
