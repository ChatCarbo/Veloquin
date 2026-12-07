# Moteur de secours : la WebView du système (phase P2b)

Servo reste le moteur de Veloquin, par défaut et à chaque lancement. Quand un
site ne marche pas avec Servo, l'utilisateur peut cliquer sur l'icône
« moteur » de la rangée (à droite des flèches) : la page est rouverte dans la
WebView du système. Un second clic revient à Servo. Rien ne bascule jamais
tout seul, et Veloquin ne le suggère jamais.

| Plateforme | WebView du système | Phase |
| :--- | :--- | :--- |
| Windows | WebView2 (Edge, livré avec Windows 11 et les Windows 10 à jour) | **P2b** |
| Linux | WebKitGTK | portage Linux |
| Android | Android System WebView | P6 |

Le code est dans `crates/webview` (crate `veloquin-webview`), par la crate
[wry](https://github.com/tauri-apps/wry) 0.58 (celle de Tauri), plus quelques
appels directs à l'API COM de WebView2 (`webview2-com` 0.39, la même version
que wry) pour ce que wry n'expose pas.

## Couche « moteur »

`veloquin_core::Engine` est le trait que la rangée, la barre, les favoris et
le blocage pub utilisent : adresse, chargement, Précédent/Suivant, zoom,
clavier, scripts. Servo l'implémente dans `crates/app/src/engine.rs`
(`ServoPage`), la WebView dans `crates/webview`. Ce qui reste propre à Servo
(dessin, souris et clavier envoyés à la page, pages d'erreur) passe encore
directement par le `WebView` de Servo.

## Bascule

Décisions de ChatCarbo (décembre 2026) :

- tout est effacé sauf l'adresse de la page : en quittant Servo, ses cookies,
  son stockage local et de session et son cache HTTP
  (`SiteDataManager::clear_site_data`, `clear_cookies`,
  `NetworkManager::clear_cache`) ; en quittant la WebView, la WebView
  elle-même et tout son dossier de données ;
- Précédent/Suivant repartent de zéro, le zoom revient à 100 % ;
- les favoris ne sont jamais touchés ;
- chaque lancement repart sur Servo ;
- une seule icône « moteur » dessinée pour Veloquin (pas de logo de Servo ni
  de WebView), le nom du moteur actif dans une infobulle au survol. En mode
  secours, l'icône est turquoise.

## Aucune trace

- WebView2 tourne en mode **InPrivate** (`with_incognito`) : cookies, cache,
  stockage restent en mémoire.
- Son dossier de données (le navigateur WebView2 en a toujours un) est à
  nous : `%LOCALAPPDATA%\Veloquin\webview`, jamais le dossier par défaut de
  WebView2 (à côté de l'exécutable). Il est effacé au démarrage, à chaque
  bascule et à la fermeture. Les processus de WebView2 se ferment un peu
  après la WebView et gardent leurs fichiers ouverts : on réessaie quelques
  secondes, et le prochain démarrage finit le ménage au besoin.
- Pas d'enregistrement des mots de passe ni du remplissage automatique, pas
  d'outils de développement.
- Protection contre le pistage de WebView2 au niveau **strict**
  (`ICoreWebView2Profile3::SetPreferredTrackingPreventionLevel`), qui bloque
  aussi une bonne part des cookies tiers.

## Blocage pub et pisteurs

- Chaque requête passe par `WebResourceRequested` (filtre `*`, toutes les
  sources, iframes et workers compris quand le runtime a
  `ICoreWebView2_22`), avec **le même moteur de filtres** que Servo
  (`Blocking::should_block_url`). Une requête bloquée reçoit une réponse 403
  vide. La page elle-même n'est jamais bloquée.
- Filtres cosmétiques : le même script que pour Servo, exécuté à
  `DOMContentLoaded` puis à la fin du chargement (`ExecuteScript`, résultat
  en JSON).
- Liens de pistage : chaque navigation de la page (redirections comprises)
  passe par `NavigationStarting` ; une adresse porteuse de paramètres de
  pistage est annulée et rechargée nettoyée.
- User-Agent : celui de WebView2, sans imitation (règle de la spec).

## Onglet unique et nouvelles fenêtres

wry refuse toutes les nouvelles fenêtres (aucun gestionnaire donné).
Veloquin écoute aussi `NewWindowRequested` : une ouverture qui suit un clic
de l'utilisateur (`IsUserInitiated`) est chargée dans l'onglet unique, les
autres sont ignorées, comme avec Servo.

## Clavier

La WebView est une fenêtre native : quand elle a le clavier, la fenêtre de
Veloquin ne voit plus les touches. Les raccourcis de Veloquin sont donc
attrapés par `AcceleratorKeyPressed` : Ctrl+L, Alt+D, F6 (barre), Ctrl+D
(étoile), Ctrl+=, Ctrl++, Ctrl+−, Ctrl+0 (zoom, lus d'après la disposition
du clavier : le « - » est sur la touche 6 en AZERTY). F5, Ctrl+R, Alt+← et
Alt+→ restent gérés par WebView2. Le zoom de WebView2 au clavier et à la
molette est coupé (`with_hotkeys_zoom(false)`) pour que le pourcentage de la
rangée reste juste.

Un clic dans la barre rend le clavier à la fenêtre (`focus_parent`), un clic
dans la page le donne à la WebView (`GotFocus` ferme alors la barre).

## Suggestions de la barre

L'interface Slint est composée dans la fenêtre principale, sous la WebView :
elle ne peut pas la recouvrir. En mode secours, les suggestions s'ouvrent
dans une petite fenêtre à part (`crates/app/src/popup.rs`), sans bord, hors
de la barre des tâches, rattachée à la fenêtre principale, montrée sans
prendre le clavier (`WS_EX_NOACTIVATE`, `SW_SHOWNOACTIVATE`). Elle affiche
la même image Slint (la partie sous la rangée), copiée en logiciel par
softbuffer, et renvoie souris et clavier à l'interface.

## Limites connues (P2b)

- Téléchargements (P3) : WebView2 télécharge lui-même, sans son panneau,
  dans le dossier Téléchargements sous un nom libre ; Veloquin affiche sa
  fenêtre de fin (voir docs/downloads.md). Pas de reprise maison ici : un
  téléchargement en cours est annulé à la bascule et à la fermeture.
- La protection contre le pistage et le blocage par requêtes ne sont pas
  exactement ceux de Servo : le blocage est un peu moins uniforme (prévu par
  la spec).
- Le repli `https` → `http` d'une adresse tapée sans schéma ne vaut que pour
  Servo ; WebView2 affiche sa propre page d'erreur.
- Une icône « moteur » n'apparaît que si le runtime WebView2 est installé.
