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
| Mode sombre | `WebView::notify_theme_change(Theme::Dark)` | Existe |
| Aucun fichier de config | `Opts { config_dir: None, temporary_storage: false, .. }` | Existe. Sans `config_dir`, cookies, HSTS et cache d'authentification ne sont jamais lus ni écrits sur disque, et le cache HTTP reste en RAM. |

## Phases suivantes

| Besoin (spec) | Phase | API trouvée | État |
| :--- | :--- | :--- | :--- |
| Intercepter `window.open` / `target=_blank` | P1 | `request_create_new(parent, CreateNewWebViewRequest)` | **À contourner** : la requête ne donne pas l'URL. Piste : créer un `WebView` auxiliaire invisible, récupérer l'URL à sa première `request_navigation`, la charger dans le `WebView` principal, puis lâcher l'auxiliaire. |
| Historique de navigation en RAM | P1 | `notify_history_changed(entries, current)`, `clear_session_history` | Existe |
| Bloquer pubs et pisteurs | P2 | `load_web_resource(webview, WebResourceLoad)` + `intercept(WebResourceResponse)` / `cancel()` | Existe. La requête expose URL, méthode, en-têtes, destination, référent, `is_for_main_frame`. |
| Nettoyer les paramètres de pistage des liens | P2 | `request_navigation(NavigationRequest)` : `allow` / `deny` puis `load` de l'URL nettoyée | Existe, à valider (coût d'un double chargement). |
| Téléchargements | P3 | Aucune API de téléchargement. `load_web_resource` voit la requête, pas la réponse. | **À contourner** comme prévu : retéléchargement `reqwest`. Détection des `Content-Disposition` à étudier. |
| `WebViewBuilder::cookies_session_only()` (spec 4) | P3/P5 | N'existe pas | **Inutile** : sans `config_dir`, tous les cookies restent en RAM. |
| `shutdown()` du `WebView` fantôme | P3 | Pas de méthode. Un `WebView` est détruit quand sa dernière poignée est lâchée (`notify_closed`). | **À contourner** : lâcher la poignée + timeout + rechargement si blocage. |
| Cache HTTP en RAM, taille bornée | P5 | Préférences `network_http_cache_size`, `network_http_cache_disabled` ; `NetworkManager::clear_cache()` | Existe (cache en mémoire). |
| Cookies tiers bloqués | P5 | Aucune préférence trouvée ; `SiteDataManager` sait lister et effacer les cookies. | **À étudier** : `load_web_resource` ne peut pas retirer un en-tête `Cookie`. Patch Servo possible. |
| User-Agent propre à Veloquin | P5 | Préférence `user_agent`, `UserAgentPlatform` | Existe |
| Anti-fingerprinting | après v1 | Rien dans l'API d'embedding | Fork nécessaire (décision fin P2) |

## Écritures disque repérées dans Servo 0.8.0 (pour P5)

Lu dans le code source, pas encore mesuré :

- **`temporary_storage: true` est un piège.** Avec la préférence
  `network_http_disk_cache` vide (défaut), Servo crée alors un cache HTTP
  SQLite `cache.sqlite3` directement dans le dossier temporaire du système
  (`servo-net`, `disk_cache.rs`, `storage_dir()`). Veloquin le laisse donc à
  `false` : sans chemin de cache, aucun cache disque.
- **Stockage web (IndexedDB, etc.).** Sans `config_dir`, `servo-storage`
  crée un dossier temporaire `clientstorage` qui est supprimé presque
  aussitôt (`client_storage.rs`), Servo se rabattant alors sur une base
  SQLite en mémoire. Il reste une écriture brève dans `%TEMP%`. À vérifier
  en P5 avec le test de surveillance du système de fichiers prévu par la
  roadmap, et à corriger par un patch si besoin.
