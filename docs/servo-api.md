# API Servo utilisées par Veloquin

Version figée : **`servo` 0.8.0** (crates.io, publiée le 7 novembre 2026,
Rust 1.88 minimum). Vérifié dans le code source du crate le 5 décembre 2026.
Règle de la roadmap : une version de Servo par jalon, montée de version
entre deux jalons seulement.

Fonctionnalités Cargo activées : `bundled` (ressources et freetype
embarqués), `clipboard`, `js_jit`. Désactivées volontairement : `devtools`
(serveur TCP de débogage), `multiprocess`, `webgl`, `webgpu`, `webxr`,
`media-gstreamer`, `bluetooth`. À réévaluer en P7 avec le corpus de sites
(WebGL surtout).

## Utilisé en P0

| Besoin | API | État |
| :--- | :--- | :--- |
| Créer le moteur | `ServoBuilder::default().opts(..).event_loop_waker(..).build()` | Existe |
| Réveiller la boucle winit | trait `EventLoopWaker` (`clone_box`, `wake`) + `Servo::spin_event_loop()` | Existe |
| Rendu dans la fenêtre | `WindowRenderingContext::new(display, window, size)`, `make_current`, `present` | Existe (OpenGL, WGL sous Windows) |
| Un `WebView` | `WebViewBuilder::new(&servo, ctx).url(..).hidpi_scale_factor(..).delegate(..).build()` | Existe |
| Dessiner | `WebViewDelegate::notify_new_frame_ready` puis `WebView::paint()` | Existe |
| Entrées | `WebView::notify_input_event(InputEvent::{MouseMove, MouseButton, Wheel, Keyboard})` | Existe |
| Titre, curseur | `notify_page_title_changed`, `notify_cursor_changed` | Existe |
| Précédent / Recharger | `can_go_back`, `go_back`, `go_forward`, `reload` | Existe |
| Plantage du rendu | `notify_crashed`, on recharge (décision de ChatCarbo) | Existe |
| Mode sombre | `WebView::notify_theme_change(Theme::Dark)` | Existe. **Retiré en P1** à la demande de ChatCarbo : forcé, il donnait du texte gris clair sur fond blanc dans les pages sans couleurs propres. Les pages gardent leurs couleurs. |
| Aucun fichier de config | `Opts { config_dir: None, temporary_storage: false, .. }` | Existe. Sans `config_dir`, cookies, HSTS et cache d'authentification ne sont jamais lus ni écrits sur disque. Le cache HTTP, lui, va sur disque depuis la fin de P1 (ligne suivante). |
| Cache HTTP sur disque, jetable | Préférences `network_http_disk_cache` (chemin de la base SQLite) et `network_http_disk_cache_size` (100 Mo) | Existe. Décision de ChatCarbo (2026-12-05) : le cache disque est permis mais effacé à la fermeture et au démarrage (reste d'un plantage). Dossier à part : `%LOCALAPPDATA%\Veloquin\cache` sous Windows, `~/.cache/veloquin` sous Linux, jamais celui des favoris (`crates/app/src/cache.rs`). `temporary_storage` doit rester à `false` : avec un chemin explicite, Servo désactiverait le cache. Vérifié sous Linux : base et fichiers `-wal`/`-shm` créés, dossier supprimé à la fermeture. |

## Utilisé en P1

| Besoin | API | État |
| :--- | :--- | :--- |
| Page sous la rangée Slint | `WindowRenderingContext::offscreen_context(taille)` : la page est rendue hors écran, puis copiée sous la rangée avec `OffscreenRenderingContext::render_to_parent_callback()` | Existe, **avec un piège** : la copie efface la zone cible *avant* de lier le framebuffer cible. Juste après `WebView::paint()`, c'est encore le framebuffer de la page qui est lié : la copie efface la page elle-même et l'écran reste noir. Parade : `window_context.prepare_for_rendering()` avant d'appeler la copie (`crates/app/src/compose.rs`). |
| `window.open` / `target=_blank` dans l'onglet unique | `request_create_new` + `CreateNewWebViewRequest::builder` | **Contourné** : un `WebView` auxiliaire caché, sur le même contexte de rendu que la page (un contexte à part créerait une seconde instance WebRender), refuse sa première vraie navigation (`request_navigation`), on charge l'URL dans l'onglet unique, puis on le lâche (`crates/app/src/tabs.rs`). Vérifié avec un lien `target=_blank` et un `window.open()`. Limite assumée : la page ouvrante perd le lien `window.opener` (fenêtres OAuth). Décision de ChatCarbo : une ouverture qui ne suit pas, dans les 5 s, un clic ou une touche envoyé à la page est ignorée (`window.open()` renvoie null) ; Servo 0.8 ne transmet pas l'activation utilisateur, Veloquin la mesure lui-même et un geste ne sert qu'une fois. |
| Précédent grisé ou non | `notify_history_changed` + `can_go_back` | Existe |
| Adresse et titre | `notify_url_changed`, `notify_page_title_changed` | Existe |
| Mémoire : pages gardées pour Précédent/Suivant | préférence `session_history_max_length` (20 par défaut) via `ServoBuilder::preferences` | Existe. Veloquin la met à 2 : au-delà, Précédent recharge la page au lieu de garder 20 pages vivantes en RAM. |

## Slint (interface)

- **Version figée à 1.17.1.** Slint 1.18 et 1.19 utilisent `parley` 0.12, qui
  demande ICU4X 2.3, alors que `mozjs` (le moteur JavaScript de Servo 0.8.0)
  fige `icu_capi` à 2.1.2 : Cargo ne trouve aucune combinaison. Même blocage
  noté dans l'exemple Servo du dépôt Slint
  ([servo/mozjs#831](https://github.com/servo/mozjs/issues/831)). À revoir
  à la prochaine montée de Servo.
- **Rendu logiciel seulement** (`renderer-software`), sans backend winit de
  Slint : Veloquin garde sa fenêtre winit, Slint dessine la rangée dans un
  tampon RGBA de la largeur de la fenêtre et de 46 px de haut (plus les
  suggestions quand elles sont ouvertes), copié par-dessus la page. Pas de
  second contexte GPU, donc pas de repli egui nécessaire.
- Police Inter (licence OFL, `crates/ui/fonts/OFL.txt`), réduite au latin,
  intégrée au binaire. Les caractères absents (titres en d'autres
  écritures) passent par les polices du système.
- Traductions : `@tr()` en anglais dans `crates/ui/ui/veloquin.slint`,
  français dans `crates/ui/lang/fr/LC_MESSAGES/veloquin-ui.po`, intégrées
  au binaire (`with_bundled_translations`). Piège : la langue ne peut être
  choisie qu'**après** la création du composant Slint, sinon
  `select_bundled_translation` échoue sans bruit. Un test vérifie que
  chaque `@tr()` a sa traduction.

## Phases suivantes

| Besoin (spec) | Phase | API trouvée | État |
| :--- | :--- | :--- | :--- |
| Bloquer pubs et pisteurs | P2 | `load_web_resource(webview, WebResourceLoad)` + `intercept(WebResourceResponse)` / `cancel()` | Existe. La requête expose URL, méthode, en-têtes, destination, référent, `is_for_main_frame`. |
| Nettoyer les paramètres de pistage des liens | P2 | `request_navigation(NavigationRequest)` : `allow` / `deny` puis `load` de l'URL nettoyée | Existe, à valider (coût d'un double chargement). |
| Téléchargements | P3 | Aucune API de téléchargement. `load_web_resource` voit la requête, pas la réponse. | **À contourner** comme prévu : retéléchargement `reqwest`. Détection des `Content-Disposition` à étudier. |
| `WebViewBuilder::cookies_session_only()` (spec 4) | P3/P5 | N'existe pas | **Inutile** : sans `config_dir`, tous les cookies restent en RAM. |
| `shutdown()` du `WebView` fantôme | P3 | Pas de méthode. Un `WebView` est détruit quand sa dernière poignée est lâchée (`notify_closed`). | **À contourner** : lâcher la poignée + timeout + rechargement si blocage. |
| Cache HTTP en RAM, taille bornée | P5 | Préférences `network_http_cache_size`, `network_http_cache_disabled` ; `NetworkManager::clear_cache()` | Existe (cache en mémoire). |
| Cookies tiers bloqués | P5 | Aucune préférence trouvée ; `SiteDataManager` sait lister et effacer les cookies. | **À étudier** : `load_web_resource` ne peut pas retirer un en-tête `Cookie`. Patch Servo possible. |
| User-Agent propre à Veloquin | P1 | Préférence `user_agent` | **Fait en P1** : Servo 0.8 annonce par défaut « rv:153.0 … Firefox/153.0 ». Veloquin envoie « Mozilla/5.0 (plateforme) Servo/0.8.0 Veloquin/version ». |
| Avertissement http | Rien côté Servo : `url.scheme() == "http"` | « Non sécurisé » en orange au début de la barre pour toute page en http, en particulier après le repli automatique d'un https deviné qui a échoué (décision de ChatCarbo). |
| Zoom de la page (− et +, Ctrl+=/−/0) | `WebView::set_page_zoom(f32)`, `WebView::page_zoom()` | Existe. Paliers de 50 % à 300 % (`veloquin_core::zoom`). Le zoom reste le même d'une page à l'autre pendant la session et n'est pas enregistré. |
| Anti-fingerprinting | après v1 | Rien dans l'API d'embedding | Fork nécessaire (décision fin P2) |

## Écritures disque repérées dans Servo 0.8.0 (pour P5)

Lu dans le code source, pas encore mesuré :

- **`temporary_storage: true` est un piège.** Avec la préférence
  `network_http_disk_cache` vide (défaut), Servo crée alors un cache HTTP
  SQLite `cache.sqlite3` directement dans le dossier temporaire du système
  (`servo-net`, `disk_cache.rs`, `storage_dir()`), et avec un chemin
  explicite il désactive le cache. Veloquin le laisse donc à `false` et
  donne son propre chemin, effacé au démarrage et à la fermeture.
- **Stockage web (IndexedDB, etc.).** Sans `config_dir`, `servo-storage`
  crée un dossier temporaire `clientstorage` qui est supprimé presque
  aussitôt (`client_storage.rs`), Servo se rabattant alors sur une base
  SQLite en mémoire. Il reste une écriture brève dans `%TEMP%`. À vérifier
  en P5 avec le test de surveillance du système de fichiers prévu par la
  roadmap, et à corriger par un patch si besoin.
