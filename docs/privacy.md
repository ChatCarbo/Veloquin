# Confidentialité (P5)

Ce que Veloquin garde, ce qu'il envoie, et comment le vérifier. La règle :
aucune trace conservée après fermeture, sauf les favoris, les listes de
filtres et les fichiers téléchargés.

## Ce qui reste en mémoire

| Donnée | Où | Comment |
| :--- | :--- | :--- |
| Cookies, HSTS, identifiants HTTP | RAM | Servo lancé sans dossier de profil (`config_dir: None`) |
| `localStorage`, `sessionStorage` | RAM | SQLite en mémoire, faute de profil |
| Registres de stockage de Servo | RAM | Copie modifiée de `servo-storage` : aucun dossier dans `%TEMP%` |
| IndexedDB, service workers | Désactivés | Préférences verrouillées à `false` |
| Historique | RAM, 2 pages | Pas de fichier, pas de base |
| Cache HTTP | Disque, jetable | `%LOCALAPPDATA%\Veloquin\cache`, effacé à la fermeture et au démarrage |
| Mode secours (WebView2) | Disque, jetable | `%LOCALAPPDATA%\Veloquin\webview`, InPrivate, effacé à la bascule, à la fermeture et au démarrage |

## Ce qui est envoyé aux sites

| Mesure | Effet |
| :--- | :--- |
| Cookies tiers bloqués | Une requête vers un autre site que la page part sans cookies ni identifiants, et ses `Set-Cookie` sont ignorés. « Site » = domaine enregistrable : `cdn.example.com` et `www.example.com` sont le même site. |
| Referer | Jamais envoyé à une autre origine, même après une redirection. Le site lui-même le reçoit encore (formulaires, protections CSRF). |
| Accept-Language | `fr` ou `en`, la langue de l'interface, sans région. |
| Paramètres de pistage | Retirés des liens (depuis P2) et, depuis P5, des redirections HTTP. |
| User-Agent | Celui de Veloquin, sans imitation d'un autre navigateur (depuis P1). |
| WebRTC | Coupé (adresse IP locale). |

Les trois premières lignes demandent de modifier la pile réseau de Servo :
voir [vendor/README.md](../vendor/README.md).

Limites connues :

- `document.cookie` dans un iframe d'un autre site reste possible. Ces
  cookies vivent en RAM et ne sont jamais envoyés par HTTP en contexte tiers.
- Un site intégré qui a besoin de ses cookies dans une autre page (bouton
  « Se connecter avec… » en iframe, commentaires Disqus, vidéo intégrée en
  étant connecté) ne voit pas la session de l'utilisateur. Ouvrir le site
  lui-même fonctionne.
- En mode secours, c'est la protection anti-pistage de WebView2 (niveau
  strict) qui s'applique, pas ces règles.

## Vérifier qu'aucune trace ne reste

Sous Windows, dans PowerShell, dans le dossier du build de la CI (le
script et sa page de test sont dans son sous-dossier `tools`) :

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\check-disk-writes.ps1 -Exe .\veloquin.exe
```

Le script surveille le dossier de l'utilisateur (AppData compris) et le
dossier temporaire, lance Veloquin sur une page de test qui sollicite
cookies, `localStorage`, IndexedDB et CacheStorage, attend 30 s, ferme la
fenêtre normalement, puis classe chaque écriture. Il échoue si le cache ou
le dossier de la WebView restent, ou si un fichier qui ressemble à Veloquin
ou à Servo reste ailleurs. D'autres programmes écrivent aussi pendant le
test (OneDrive, antivirus) : leurs lignes s'affichent en blanc, à examiner.
Options : `-Url https://…` pour une autre page, `-Seconds 60`. Pour tester
le mode secours, basculer à la main pendant la session.

Sous Linux, `tools/check-disk-writes.sh chemin/vers/veloquin` fait la même
chose avec `strace` et `xdotool`.
