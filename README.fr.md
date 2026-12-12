<p align="center">
  <img src="assets/assetslogo.png" alt="Logo de Veloquin">
</p>

<h1 align="center">Veloquin</h1>

<p align="center">
  Un navigateur web minimaliste à onglet unique, écrit en Rust sur le moteur Servo.<br>
  Aucune trace conservée après fermeture, pas de pub, pas de pisteurs, une seule barre pour tout.
</p>

<p align="center">
  <strong>État : en développement (version 0.7.0). Des builds de test Windows existent, pas encore prêt pour un usage quotidien.</strong>
</p>

<p align="center">
  <a href="README.md">English</a> · Français
</p>

---

## Pourquoi Veloquin

La plupart des navigateurs ne cessent de grossir : onglets, menus, synchronisation, extensions, historique. Veloquin prend le chemin inverse. Il ouvre une page à la fois, oublie tout quand on le ferme, bloque nativement la pub et les pisteurs, et se fait oublier.

## Principes

- **Onglet unique.** Une page à la fois. Les liens qui veulent ouvrir une nouvelle fenêtre se chargent dans la même vue.
- **Aucune trace conservée après fermeture.** Historique, cookies, stockage des sites et formulaires restent en RAM. Pour économiser la mémoire, le cache HTTP va sur disque pendant l'utilisation, puis il est effacé à la fermeture (et de nouveau au démarrage après un plantage). Seuls restent vos favoris, dans un petit fichier local, et vos téléchargements terminés.
- **Blocage natif.** Pubs et pisteurs sont bloqués dans le circuit réseau avec EasyList et EasyPrivacy, grâce à la crate [`adblock`](https://github.com/brave/adblock-rust) de Brave. Aucune extension nécessaire.
- **Une seule barre.** Une barre unique sert d'adresse, de recherche DuckDuckGo et d'accès aux favoris. Tapez une lettre et vos favoris apparaissent, d'autant plus lumineux qu'ils correspondent bien.
- **Interface ultra sobre.** Une fenêtre arrondie et claire, avec une seule rangée : le logo (son numéro de version en infobulle), les flèches Précédent, Suivant et Recharger, une barre large avec une loupe et une étoile pour enregistrer la page, une petite icône « moteur », puis réduire, agrandir et fermer. Pas de boutons de zoom : Ctrl + molette, Ctrl+= et Ctrl+−, le pourcentage n'apparaissant dans la barre que s'il diffère de 100 %. Une ligne de petits carrés turquoise défile en bas de la rangée pendant le chargement. Rien d'autre.
- **Rapide et frugal.** Rendu à la demande, pas de travail GPU au repos, cible souple d'environ 80 Mo de RAM au repos.

## Fonctions (périmètre v1.0)

| Domaine | Ce que ça fait |
| :--- | :--- |
| Moteur | [Servo](https://servo.org) sur toutes les plateformes, via son API d'embedding, par défaut à chaque lancement |
| Moteur de secours | La WebView du système (WebView2 sous Windows, via [wry](https://github.com/tauri-apps/wry)) pour les sites qui ne marchent pas encore avec Servo. Seulement sur clic de l'icône « moteur » (son infobulle donne le moteur actif) ; la bascule efface tout sauf l'adresse de la page, les favoris restent. Mode privé, blocage pub et nettoyage des liens toujours actifs |
| Blocage pub | EasyList, dans le circuit réseau et par masquage des emplacements vides, silencieux, sans compteur ni menu |
| Anti-pistage | EasyPrivacy, paramètres de pistage retirés des liens et des redirections HTTP (`utm_*`, `fbclid`, `gclid`...), cookies tiers bloqués, Referer jamais envoyé à un autre site, Accept-Language réduit à la langue de l'interface |
| Recherche | DuckDuckGo |
| Favoris | Étoile pour enregistrer, suggestions approximatives dès la première lettre, fichier binaire compact et versionné (postcard) |
| Téléchargements | Retéléchargés en Rust avec [reqwest](https://github.com/seanmonstar/reqwest) et les cookies de la page, reprise automatique après une coupure réseau, petit cube de 4×4 carrés turquoise après l'icône « moteur » qui se remplit selon la progression, pop-up de fin dont le bouton OK ouvre le dossier, fichiers inachevés supprimés à la fermeture. Les liens `download` et les fichiers fabriqués par la page (exports CSV, `blob:`) sont enregistrés, et une page « votre téléchargement va commencer » est suivie dans une WebView fantôme cachée |
| Langues | Français et anglais, selon la langue du système |
| Apparence | Thème clair, police du système (Segoe UI sous Windows), icônes [Lucide](https://lucide.dev) ; les pages gardent leurs propres couleurs |

Hors périmètre v1.0 : extensions, onglets multiples, historique de navigation, synchronisation, écran de réglages, thème sombre. Le brouillage d'empreinte (canvas, WebGL, polices, audio) est prévu après la v1.0.

## Captures d'écran

<p align="center">
  <img src="assets/screenshots/veloquin-bar.png" alt="La rangée unique de Veloquin : logo, flèches, barre large qui suggère un favori, boutons de fenêtre">
</p>

La rangée unique, ici avec la page zoomée à 175 % et un favori suggéré dès les premières lettres tapées.

## Avancement

Veloquin avance phase par phase, une pull request par phase, chacune testée sous Windows avant de passer à la suivante.

| Phase | Contenu | État |
| :--- | :--- | :--- |
| P0 | Fondations : Servo intégré dans une fenêtre Windows | Terminée (0.0.1) |
| P1 | Onglet unique, interface Slint, barre unique, favoris | Terminée (0.1.0) |
| P2 | Blocage des pubs et des pisteurs (EasyList, EasyPrivacy, nettoyage des liens) | Terminée (0.2.0) |
| P2b | Moteur de secours (WebView2 via wry), icône « moteur », nouvelle charte claire | Terminée (0.3.0) |
| P3 | Téléchargements avec reprise automatique, indicateur en cube, pop-up de fin ; liens `download`, fichiers fabriqués en JavaScript (`blob:`, `data:`), WebView fantôme pour les pages « votre téléchargement va commencer » | Terminée (0.5.0) |
| P5 | Confidentialité : cookies tiers bloqués, Referer gardé dans l'origine de la page, redirections nettoyées, plus aucun dossier temporaire laissé par Servo, script qui vérifie que rien ne reste sur disque | Terminée (0.6.0) |
| P4 | Énergie : allocateur mimalloc, page mise en veille quand la fenêtre est réduite (minuteurs JS à 1 Hz, plus d'animation ni de dessin), script qui mesure démarrage, RAM, processeur et carte graphique | En test (0.7.0) |

Viendront ensuite le reste de la v1.0 sous Windows, le portage Linux, puis Android.

## Plateformes

| Ordre | Plateforme | État |
| :--- | :--- | :--- |
| 1 | Windows `x86_64` | En développement |
| 2 | Linux `x86_64` | Prévu |
| 3 | Android `arm64-v8a` | Prévu |

## Compilation

Veloquin se compile d'abord sous Windows `x86_64`. Les instructions pas à pas, avec chaque outil à installer, sont dans [docs/build-windows.md](docs/build-windows.md). En bref, une fois Visual Studio Build Tools, Rust, LLVM, CMake, Ninja et uv installés :

```powershell
git clone https://github.com/ChatCarbo/Veloquin.git veloquin
cd veloquin
cargo build --release
.\target\release\veloquin.exe
```

La première compilation construit Servo et prend du temps. Chaque pull request compile aussi un binaire Windows sur GitHub Actions, disponible dans les artefacts du run.

La version de Servo et les API de Servo utilisées par Veloquin sont suivies dans [docs/servo-api.md](docs/servo-api.md), le moteur de secours est décrit dans [docs/webview.md](docs/webview.md), la confidentialité (ce qui reste en RAM, ce qui est envoyé, comment vérifier que rien ne reste sur disque) dans [docs/privacy.md](docs/privacy.md), et l'énergie et la RAM (ce que fait Veloquin, comment le mesurer) dans [docs/energy.md](docs/energy.md).

## Organisation du dépôt

```text
veloquin/
├── crates/
│   ├── core/       # onglet unique, cycle de vie
│   ├── adblock/    # blocage des pubs et des pisteurs
│   ├── download/   # téléchargements avec reprise automatique
│   ├── ui/         # interface Slint, traductions
│   ├── platform/   # fenêtres et liens avec le système
│   ├── webview/    # moteur de secours : WebView du système (wry)
│   └── app/        # binaire principal
├── vendor/         # deux crates de Servo modifiées pour la confidentialité (voir vendor/README.md)
├── tools/          # scripts de vérification « aucune trace sur disque »
├── filters/        # notes seulement : listes téléchargées au 1er lancement
├── docs/           # guide de compilation, notes sur l'API Servo et le moteur de secours
└── Cargo.toml
```

## Licence

Le code source de Veloquin est sous [Mozilla Public License 2.0](LICENSE), comme Servo.

L'interface utilise [Slint](https://slint.dev) sous sa licence GPL 3.0. Le code source original de ce projet est donc sous MPL 2.0, mais les binaires compilés et distribués sont soumis aux termes de la [GNU GPL 3.0](LICENSE-GPLv3.txt), car ils incluent des composants sous GPL 3.0 (Slint). Chaque archive de binaire contient `LICENSE` (MPL 2.0) et `LICENSE-GPLv3.txt` à côté de l'exécutable, et chaque page de release reprend cette mention. Toute dépendance doit rester compatible avec la GPL 3.0.

Veloquin est propulsé par le moteur [Servo](https://servo.org), peut se replier sur la WebView du système via [wry](https://github.com/tauri-apps/wry), et utilise le moteur de filtrage open source [adblock-rust](https://github.com/brave/adblock-rust). Ce n'est pas un produit officiel de Brave ni de la Linux Foundation ; Servo et Brave sont des marques de leurs propriétaires respectifs.
