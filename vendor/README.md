# Copies modifiées de crates de Servo 0.8.0

Veloquin ne forke pas Servo. Pour la confidentialité (phase P5), deux crates
de Servo 0.8.0 sont remplacées par une copie modifiée, déclarée dans
`[patch.crates-io]` du `Cargo.toml` racine. Tout le reste de Servo vient de
crates.io, sans changement.

Ces copies sont celles publiées sur crates.io (version `=0.8.0`, licence
MPL 2.0, © The Servo Project Developers), sans leurs tests. Chaque ligne
ajoutée est marquée d'un commentaire `Veloquin :`. Elles sont hors du
workspace : ni formatées ni testées avec Veloquin.

## servo-net (pile réseau)

Nouveau module `veloquin.rs`, appelé depuis `http_loader.rs` :

| Changement | Où | Pourquoi |
| :--- | :--- | :--- |
| Cookies tiers bloqués | `http_network_or_cache_fetch`, étape 8.3 | Une requête vers un autre site que la page de premier niveau part sans cookies ni identifiants, et ses `Set-Cookie` sont ignorés. Servo 0.8 n'a aucune préférence pour cela, et `load_web_resource` ne peut pas retirer l'en-tête `Cookie`. |
| Referer limité à l'origine | `determine_requests_referrer` et étape 8.11 | Le Referer n'est jamais envoyé à une autre origine, même après une redirection, quelle que soit la politique de la page. |
| Redirections nettoyées | `http_redirect_fetch`, étape 3 | L'adresse d'une redirection HTTP passe par un filtre posé par Veloquin (`net::veloquin::set_redirect_filter`), qui retire les paramètres de pistage (`utm_*`, `fbclid`…). `load_web_resource` ne voit pas cette adresse dans Servo 0.8. |

« Site » a le sens du HTML : domaine enregistrable (`www.example.co.uk` →
`example.co.uk`), schéma ignoré. Le site de la page vient de la clé de
partition réseau de la requête, ou à défaut (iframe, worker) de la dernière
navigation de premier niveau du même WebView. Dans le doute, la requête est
traitée comme de premier niveau.

Limite connue : `document.cookie` dans un iframe d'un autre site reste
possible (le script ne passe pas par `http_loader`). Ces cookies vivent en
RAM et ne sont jamais envoyés par HTTP en contexte tiers.

## servo-storage (stockage des pages)

| Changement | Où | Pourquoi |
| :--- | :--- | :--- |
| Aucun dossier temporaire sans profil | `client_storage.rs` et `cache_storage.rs`, `new` | Sans `config_dir`, Servo créait un dossier dans `%TEMP%` à chaque lancement, avec une base SQLite, puis le supprimait aussitôt. Sous Windows, la suppression échoue si SQLite a déjà ouvert sa base : le dossier restait. Veloquin garde ces registres en mémoire. |

## À la prochaine montée de Servo

1. Reprendre les crates de la nouvelle version sur crates.io.
2. Y réappliquer les blocs marqués `Veloquin :` (ou vérifier qu'une
   préférence de Servo les rend inutiles).
3. Mettre à jour la version dans `[patch.crates-io]` et relancer
   `tools/check-disk-writes.ps1`.
