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

## Utilisé en P2

| Besoin | API | État |
| :--- | :--- | :--- |
| Bloquer pubs et pisteurs | `WebViewDelegate::load_web_resource(webview, WebResourceLoad)`, puis `load.intercept(WebResourceResponse::new(url)).cancel()` | Existe. Appelé pour **chaque** requête, avant tout accès réseau (`servo-net`, `main_fetch`, y compris après chaque redirection). La requête expose URL, méthode, en-têtes, `destination`, référent, `is_for_main_frame` (vrai seulement pour le document de l'onglet, faux pour un `<iframe>`), `is_redirect`. Une requête annulée échoue comme une erreur réseau. Lâcher la `WebResourceLoad` sans rien faire laisse partir la requête. Piège : le type `Destination` n'est pas réexporté par `servo` ; il vient de la crate `content-security-policy`, que Veloquin importe à la même version que Servo (`=0.9.0`) pour le traduire en type EasyList par un `match` exhaustif (`crates/app/src/blocking.rs`). À chaque montée de Servo, aligner cette version : sinon la compilation échoue (voulu). |
| Coût du blocage | Crate `adblock` 0.13.6 de Brave, EasyList + EasyPrivacy | Mesuré sous Linux (6 décembre 2026, `cargo run --release -p veloquin-adblock --example mesure`) : compilation des deux listes en 0,16 s, moteur enregistré de 6 Mo relu en 8 ms, **4,5 µs par requête**. Négligeable devant le réseau. |
| Nettoyer les paramètres de pistage des liens | `load_web_resource` sur le document de l'onglet (`is_for_main_frame`, méthode GET) | **Contourné** : `request_navigation` ne dit pas si la navigation vise l'onglet ou un `<iframe>`, et refuser puis recharger l'URL nettoyée aurait envoyé l'onglet vers l'adresse d'un `<iframe>` de pub. Veloquin répond à la place, sans réseau, une page vide qui fait `location.replace(adresse nettoyée)` : couvre liens, formulaires GET et `location =`, sans entrée dans l'historique (Précédent revient à la page d'avant, vérifié). La barre, les favoris et l'adresse de départ sont nettoyés avant le chargement. **Limite** : les redirections HTTP ne sont pas nettoyées, car dans Servo 0.8 une requête redirigée arrive avec l'adresse d'**origine** (`WebResourceRequest::url` vient de `Request::url()`, la première adresse de la liste, au lieu de `current_url()`), donc sans l'adresse de destination. Bogue à signaler à Servo. **Levé en P5** : la copie modifiée de `servo-net` passe chaque adresse de redirection par le filtre de Veloquin (`vendor/README.md`). |
| Filtres cosmétiques (masquer les emplacements de pub) | `WebView::evaluate_javascript(script, rappel)` à `LoadStatus::HeadParsed` puis `Complete` | **Existe** (point ouvert de la spec levé). Le script ajoute un `<style>` avec les sélecteurs propres au site et renvoie les classes et identifiants présents ; Veloquin y répond par les règles génériques qui les visent (`hidden_class_id_selectors`). Une règle par sélecteur : un sélecteur que Servo ne comprend pas n'invalide pas les autres. **Piège** : appeler `evaluate_javascript` depuis le rappel d'un autre `evaluate_javascript` fait paniquer Servo (`RefCell` déjà emprunté) ; le second script attend le tour de boucle suivant (`crates/app/src/blocking.rs`). Le `UserContentManager` de Servo 0.8 (`add_script`, `add_stylesheet`) existe aussi, mais il est global et ne s'applique qu'au rechargement suivant : il ne convient pas à des règles qui dépendent du site. Les scriptlets anti-adblock ne sont pas injectés en v1.0 (ils demandent les ressources de uBlock Origin). |

Les listes ne passent jamais par le réseau de Servo : elles sont téléchargées
par `reqwest` (TLS rustls, magasin de certificats du système), dans un
thread à part, au premier lancement puis une fois par jour au plus. Site
principal `easylist.to`, miroir GitHub de l'équipe EasyList en secours. Elles
sont rangées avec le moteur compilé dans `%LOCALAPPDATA%\Veloquin\filters`
(Windows) ou `~/.local/share/veloquin/filters` (Linux), hors du dossier du
cache effacé à chaque fermeture.

## Slint (interface)

- **Version figée à 1.17.1.** Slint 1.18 et 1.19 utilisent `parley` 0.12, qui
  demande ICU4X 2.3, alors que `mozjs` (le moteur JavaScript de Servo 0.8.0)
  fige `icu_capi` à 2.1.2 : Cargo ne trouve aucune combinaison. Même blocage
  noté dans l'exemple Servo du dépôt Slint
  ([servo/mozjs#831](https://github.com/servo/mozjs/issues/831)). À revoir
  à la prochaine montée de Servo.
- **Rendu logiciel seulement** (`renderer-software`), sans backend winit de
  Slint : Veloquin garde sa fenêtre winit, Slint dessine la rangée dans un
  tampon RGBA de la largeur de la fenêtre et de 48 px de haut (plus les
  suggestions quand elles sont ouvertes), copié par-dessus la page. Pas de
  second contexte GPU, donc pas de repli egui nécessaire.
- Police du système, aucune police embarquée (charte graphique du
  6 décembre 2026) : `default-font-family` vaut « Segoe UI » sous Windows
  (`veloquin_ui::system_font_family`). Segoe UI Variable n'est pas demandée :
  police variable, pas sûr que le rendu logiciel de Slint la charge.
  Icônes Lucide (licence ISC, `crates/ui/icons/LICENSE-lucide.txt`).
- Traductions : `@tr()` en anglais dans `crates/ui/ui/veloquin.slint`,
  français dans `crates/ui/lang/fr/LC_MESSAGES/veloquin-ui.po`, intégrées
  au binaire (`with_bundled_translations`). Piège : la langue ne peut être
  choisie qu'**après** la création du composant Slint, sinon
  `select_bundled_translation` échoue sans bruit. Un test vérifie que
  chaque `@tr()` a sa traduction.

## Phases suivantes

| Besoin (spec) | Phase | API trouvée | État |
| :--- | :--- | :--- | :--- |
| Téléchargements | P3 | Aucune API de téléchargement. `load_web_resource` voit la requête, pas la réponse. Une réponse interceptée en « 204 No Content » annule la navigation (la page reste). Un type que Servo ne sait pas afficher donne une page interne « Unknown content type (…) » ; `Content-Disposition` est ignoré. | **Fait en P3** : extension connue → 204 + retéléchargement `reqwest` ; sinon page interne repérée à la fin du chargement → retour arrière + retéléchargement. Cookies : `SiteDataManager::cookies_for_url`. Voir docs/downloads.md. |
| `WebViewBuilder::cookies_session_only()` (spec 4) | P3/P5 | N'existe pas | **Inutile** : sans `config_dir`, tous les cookies restent en RAM. |
| `shutdown()` du `WebView` fantôme | P3 | Pas de méthode. Un `WebView` est détruit quand sa dernière poignée est lâchée (`notify_closed`). | **Fait en 0.5.0** : poignée lâchée au tour suivant, délai de 30 s (crates/app/src/ghost.rs). |
| Attribut `download`, adresses `blob:` | P3 | Ignorés : Servo navigue vers l'adresse. Pas de canal page → application, sauf `show_console_message`. `UserContentManager` injecte un script au début de chaque page. | **Fait en 0.5.0** : script injecté, messages `console.log` à préfixe secret (crates/app/src/page_files.rs). |
| Cache HTTP en RAM, taille bornée | P5 | Préférences `network_http_cache_size`, `network_http_cache_disabled` ; `NetworkManager::clear_cache()` | Existe (cache en mémoire). |
| Cookies tiers bloqués | P5 | Aucune préférence trouvée ; `SiteDataManager` sait lister et effacer les cookies ; `load_web_resource` ne peut pas retirer un en-tête `Cookie`. | **Fait en P5** par une copie modifiée de `servo-net` (`[patch.crates-io]`, `vendor/README.md`) : une requête vers un autre site que la page part sans cookies ni identifiants, ses `Set-Cookie` sont ignorés. Le site de la page vient de `RequestClient::network_partition_key`, ou de la dernière navigation de premier niveau du WebView. |
| Referer | P5 | Aucune préférence ; Servo applique la politique de la page (`strict-origin-when-cross-origin` par défaut). | **Fait en P5** dans la copie de `servo-net` : jamais envoyé à une autre origine, même après une redirection. |
| Accept-Language | P5 | Préférence `intl_locale_override` (lue une fois, au premier chargement) | **Fait en P5** : « fr » ou « en », la langue de l'interface, sans région. |
| User-Agent propre à Veloquin | P1 | Préférence `user_agent` | **Fait en P1** : Servo 0.8 annonce par défaut « rv:153.0 … Firefox/153.0 ». Veloquin envoie « Mozilla/5.0 (plateforme) Servo/0.8.0 Veloquin/version ». |
| Avertissement http | Rien côté Servo : `url.scheme() == "http"` | « Non sécurisé » en orange au début de la barre pour toute page en http, en particulier après le repli automatique d'un https deviné qui a échoué (décision de ChatCarbo). |
| Zoom de la page (− et +, Ctrl+=/−/0) | `WebView::set_page_zoom(f32)`, `WebView::page_zoom()` | Existe. Paliers de 50 % à 300 % (`veloquin_core::zoom`). Le zoom reste le même d'une page à l'autre pendant la session et n'est pas enregistré. |
| Page en veille, fenêtre réduite | P4 | `WebView::hide()` / `show()` : le peintre retire la page et le constellation « étrangle » ses pipelines (`SetThrottled`) : minuteurs JS au minimum de la préférence `js_timers_minimum_duration` (1000 ms), animations et `requestAnimationFrame` arrêtés. | **Fait en P4**. **Piège** : tant que `WebView::paint()` n'est pas appelé, Servo rappelle `notify_new_frame_ready` à chaque `spin_event_loop`. Y répondre par `request_redraw` sans peindre fait tourner la boucle à vide (un cœur à 100 %) : fenêtre cachée, Veloquin note l'image en attente et la peint au retour. |
| Arrêt d'un script trop long (5 s) | P4 | Aucune préférence. Le rappel d'interruption de SpiderMonkey (`JS_AddInterruptCallback`) est privé à `servo-script` et ne sert qu'à l'arrêt du thread. | **Pas fait** : reporté à une version de Servo qui l'expose (docs/energy.md). |
| Allocateur global | P4 | `servo-allocator` déclare lui-même le `#[global_allocator]` (système sous Windows, jemalloc en option ailleurs). | **Fait en P4** par une copie modifiée de `servo-allocator` : mimalloc partout (`vendor/README.md`). |
| Anti-fingerprinting | après v1 | Rien dans l'API d'embedding | Fork nécessaire (décision fin P2) |
| Tout oublier à la bascule vers la WebView de secours | P2b | `servo.site_data_manager()` : `site_data(StorageType::all())`, `clear_site_data(..)`, `clear_cookies(None)` ; `servo.network_manager().clear_cache()` | **Fait en P2b** (`AppState::forget_servo_data`). Voir docs/webview.md. |

## Écritures disque de Servo 0.8.0 (P5)

Lu dans le code source, puis vérifié sous Linux avec
`tools/check-disk-writes.sh` (strace) et, sous Windows, avec
`tools/check-disk-writes.ps1` :

- **`temporary_storage: true` est un piège.** Avec la préférence
  `network_http_disk_cache` vide (défaut), Servo crée alors un cache HTTP
  SQLite `cache.sqlite3` directement dans le dossier temporaire du système
  (`servo-net`, `disk_cache.rs`, `storage_dir()`), et avec un chemin
  explicite il désactive le cache. Veloquin le laisse donc à `false` et
  donne son propre chemin, effacé au démarrage et à la fermeture.
- **Registres de stockage (`servo-storage`).** Sans `config_dir`,
  `ClientStorage` et `CacheStorage` créaient chacun un dossier temporaire
  dans `%TEMP%` (avec une base SQLite `reg.sqlite` pour le premier), supprimé
  aussitôt, mais pas sous Windows si SQLite l'avait déjà ouvert. **Corrigé
  en P5** dans la copie de `servo-storage` : registres en mémoire, aucun
  dossier.
- **IndexedDB** écrirait ses bases dans des dossiers créés par
  `ClientStorage`, même sans profil (et, avec le registre en mémoire, dans
  un dossier `bottles` relatif au dossier courant). Désactivé par défaut
  dans Servo 0.8 : Veloquin verrouille `dom_indexeddb_enabled` et
  `dom_serviceworker_enabled` à `false`.
- `localStorage` et `sessionStorage` : SQLite en mémoire sans `config_dir`
  (`webstorage/engines/sqlite.rs`).
