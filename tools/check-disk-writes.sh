#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Vérifie que Veloquin ne laisse aucune trace sur disque après fermeture
# (P5), version Linux. Trace avec strace toutes les ouvertures en écriture,
# créations de dossiers et renommages du processus, pendant une session :
# lancement, page de test, attente, fermeture par le bouton de la fenêtre.
#
# Usage : tools/check-disk-writes.sh chemin/vers/veloquin [adresse] [secondes]
# Demande strace et xdotool (et un serveur X : xvfb-run convient).
set -euo pipefail

exe=${1:?chemin de veloquin}
here=$(cd "$(dirname "$0")" && pwd)
url=${2:-file://$here/disk-test.html}
seconds=${3:-20}
log=$(mktemp)
trap 'rm -f "$log"' EXIT

data=${XDG_DATA_HOME:-$HOME/.local/share}/veloquin
cache=${XDG_CACHE_HOME:-$HOME/.cache}/veloquin
downloads=$(xdg-user-dir DOWNLOAD 2>/dev/null || echo "$HOME/Downloads")

strace -f -qq -o "$log" \
    -e trace=open,openat,openat2,creat,mkdir,mkdirat,rename,renameat,renameat2,link,linkat,symlink,symlinkat \
    "$exe" "$url" &
pid=$!
sleep "$seconds"
# Bouton Fermer de la rangée du haut (46 × 32 px, coin haut droit).
window=$(xdotool search --sync --pid "$(pgrep -P $pid -n || echo $pid)" 2>/dev/null | head -1 ||
    xdotool search --sync --name . | head -1)
eval "$(xdotool getwindowgeometry --shell "$window")"
xdotool mousemove --window "$window" $((WIDTH - 23)) 16 click 1
for _ in $(seq 40); do kill -0 $pid 2>/dev/null || break; sleep 0.5; done
if kill -0 $pid 2>/dev/null; then
    echo "Veloquin ne s'est pas fermé en 20 s : arrêt forcé." >&2
    kill -9 $pid
fi
wait $pid 2>/dev/null || true

# Chemins ouverts en écriture (O_WRONLY, O_RDWR, O_CREAT) ou créés.
written=$(grep -E 'O_WRONLY|O_RDWR|O_CREAT|mkdir|rename|link\(' "$log" |
    grep -v ' = -1 ' |
    grep -oE '"[^"]+"' | tr -d '"' |
    grep -vE '^/(dev|proc|sys|run)/|^/tmp/\.X11-unix|^pipe:|^socket:' |
    sort -u || true)

failed=0
echo "Dossiers de session (doivent avoir disparu) :"
for dir in "$cache" "$data/webview"; do
    if [ -e "$dir" ]; then echo "  RESTE   $dir"; failed=1; else echo "  effacé  $dir"; fi
done
echo
echo "Écritures hors des exceptions (favoris, filtres, cache, téléchargements) :"
others=0
driver=0
while IFS= read -r path; do
    [ -z "$path" ] && continue
    case "$path" in
        "$data"/filters* | "$data"/bookmarks.vlqb* | "$cache"* | "$data"/webview* | "$downloads"/*) continue ;;
        "$data" | "${data%/veloquin}") continue ;;
        # Cache de shaders du pilote graphique Mesa : programmes de rendu de
        # WebRender, identiques d'une page à l'autre, hors de Veloquin.
        "${XDG_CACHE_HOME:-$HOME/.cache}"/mesa_shader_cache*) driver=1; continue ;;
    esac
    others=1
    if [ -e "$path" ]; then
        echo "  reste   $path"
        failed=1
    else
        echo "  effacé  $path"
    fi
done <<< "$written"
[ $others -eq 0 ] && echo "  aucune"
[ $driver -eq 1 ] && echo "  (cache de shaders du pilote Mesa ignoré : rien de propre aux pages)"
echo
if [ $failed -ne 0 ]; then
    echo "ÉCHEC : Veloquin a laissé des traces."
    exit 1
fi
echo "OK : aucune trace hors des exceptions prévues."
