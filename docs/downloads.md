# Téléchargements (P3, 0.4.0 à 0.5.0)

Servo 0.8 n'a aucune API de téléchargement : il essaie d'afficher tout ce
qu'il reçoit. Veloquin repère donc les fichiers lui-même, puis les
retélécharge avec `reqwest` (crate `veloquin-download`).

## Repérage dans Servo (`crates/app/src/downloads.rs`)

1. **À la requête.** Une navigation `GET` de la page vers une adresse dont
   l'extension annonce un fichier (`.zip`, `.exe`, `.msi`, `.pdf`, `.7z`,
   `.iso`, `.docx`… liste dans `crates/download/src/name.rs`) reçoit, dans
   `load_web_resource`, une réponse interceptée « 204 No Content ». Servo
   annule alors la navigation : la page reste affichée, rien n'est chargé
   deux fois.
2. **Après coup.** Pour un lien sans extension, une redirection ou un
   `Content-Disposition: attachment`, Servo charge la réponse et affiche sa
   page interne « Unknown content type (type) ». À la fin du chargement, un
   petit script la reconnaît : Veloquin revient à la page précédente (ou à
   une page vide) et retélécharge le fichier. Le fichier passe alors deux
   fois sur le réseau.

Les images, sons, vidéos, textes et JSON restent affichés par Servo.

Une adresse qui a donné un fichier est retenue pendant la session : une
nouvelle navigation vers elle est coupée tout de suite (204). Le même
fichier n'est pas relancé avant une minute. Sans cela, une page qui lance
le téléchargement toute seule à son chargement (page « merci » de Firefox)
était rechargée par le retour arrière et relançait le fichier sans fin.
Si cela arrive quand même, Veloquin affiche une page vide au lieu de
revenir en arrière.

La requête est refaite avec les cookies du site
(`SiteDataManager::cookies_for_url`) et le même User-Agent. Un fichier
issu d'un formulaire (`POST`) n'est jamais redemandé : message clair.

## Liens `download` et fichiers fabriqués par la page (`crates/app/src/page_files.rs`)

Servo 0.8 ignore l'attribut `download` des liens : il navigue vers
l'adresse et affiche le fichier (image, JSON, CSV en texte), ou une page
vide pour une adresse `blob:`. Un script, `download_hook.js`, est injecté
au début de chaque page (`UserContentManager`). Il attrape :

- les clics sur un lien `<a download>` de la page (en dernier, si la page
  n'a pas annulé le clic elle-même) ;
- `a.click()` et `a.dispatchEvent(click)` sur un lien fabriqué en
  JavaScript et jamais inséré dans la page (FileSaver.js, exports CSV) ;
- `URL.createObjectURL` : le `Blob` est gardé pour pouvoir être lu même si
  la page révoque l'adresse juste après le clic.

Puis :

- adresse http(s) : Veloquin la retélécharge (cookies du site, nom
  proposé par l'attribut, sauf si le serveur en donne un) ;
- adresse `blob:` ou `data:` : le contenu est lu dans la page et passé par
  morceaux de 768 Kio en base64, puis écrit comme un téléchargement (même
  réservation de nom, même fenêtre de fin). 100 Mio au plus : le fichier
  transite en mémoire.

Le canal est `console.log`, que Servo transmet à l'application
(`show_console_message`). Chaque message commence par un préfixe tiré au
hasard à chaque lancement, gardé dans la fermeture du script : la page ne
peut ni le lire ni fabriquer un faux message. Les fonctions utilisées
(`console.log`, `JSON.stringify`, `fetch`…) sont capturées avant que la
page ne puisse les remplacer.

Non couvert : une navigation vers une adresse `blob:` sans attribut
`download` (`location = blobUrl`, `window.open(blobUrl)`), et les `blob:`
créés dans un Worker. Ils restent pour la v1.1.

## WebView fantôme (`crates/app/src/ghost.rs`)

Quand le retéléchargement d'un lien vers un fichier reçoit une page HTML
au lieu du fichier (page « votre téléchargement va commencer »,
redirection en JavaScript ou `<meta refresh>`, cookies posés par un
script), `veloquin-download` ne l'enregistre pas : il la rend à
l'application, qui l'ouvre dans un `WebView` Servo caché.

- La page s'y charge avec son JavaScript, hors de la vue de l'utilisateur ;
  l'onglet ne bouge pas.
- La première navigation vers un fichier (extension connue) est coupée
  (204) et le fichier part dans `veloquin-download`, avec les cookies que
  la page vient de poser. Sinon, la page interne « Unknown content type »
  est reconnue en fin de chargement.
- Ce que le fantôme trouve est enregistré tel quel (pas de second
  fantôme).
- Un seul fantôme à la fois, les suivants attendent. 30 s au plus, puis
  destruction et message « la page n'a pas fourni le fichier ».
- Pubs et pisteurs bloqués comme dans la page ; pas de fenêtre, pas de
  permission.
- Servo 0.8 n'a pas de `shutdown()` : le `WebView` est détruit quand sa
  dernière poignée est lâchée, au tour de boucle suivant. Rien ne peut
  bloquer l'interface.
- Cookies : le magasin unique de Servo, en RAM. Rien sur le disque.
- Écart à la spec : le fantôme n'est pas détruit quand l'utilisateur
  change de page (il ne vit que 30 s et ne touche pas l'onglet).
- Un lien `<a download>` vers une page HTML enregistre la page telle quelle
  (la page l'a demandé), sans fantôme.

## Retéléchargement (`crates/download`)

- Un fil par téléchargement, client `reqwest` bloquant sans décompression
  automatique. Délai de 30 s par opération (envoi, chaque lecture), pas de
  limite de durée totale.
- Nom : `Content-Disposition` (`filename*` UTF-8 d'abord, puis `filename`,
  UTF-8 ou Latin-1), sinon le dernier segment de l'adresse ; nettoyé pour
  Windows (caractères interdits, CON/NUL…, 150 caractères au plus) ;
  « nom (1).ext » si le nom est pris (« a (1).tar.gz »).
- Le nom final est **réservé** dès le départ par un fichier vide créé avec
  `create_new` (atomique, comme Firefox) : deux téléchargements n'ont jamais
  le même nom, un fichier existant n'est jamais écrasé, et sans nom libre
  (999 essais) le téléchargement échoue au lieu de reprendre un nom pris.
- Écriture dans le dossier Téléchargements sous `nom.veloquin.part`, qui
  prend la place du fichier vide à la fin. Si ce fichier a été rempli
  entre-temps (plus à nous), un autre nom libre est réservé.
- Sous Windows, le `.veloquin.part` reçoit la marque « venu d'Internet »
  (flux `Zone.Identifier`, `ZoneId=3`, sans l'adresse d'origine), qu'il
  garde une fois renommé : SmartScreen et Smart App Control la vérifient,
  comme pour un fichier téléchargé par un autre navigateur.
- Coupure réseau : nouvel essai après 1, 2, 4… 30 s, avec
  `Range: bytes=N-` et `If-Range` (ETag fort ou Last-Modified). Réponse
  `200` = le serveur repart du début, le fichier est vidé. Abandon après
  10 min de coupure continue.
- Lien à usage unique ou expiré (401, 403, 404, 410) : échec sans nouvel
  essai.
- Fermeture : les fils s'arrêtent, les `.veloquin.part` sont effacés et
  les noms réservés rendus (fichier vide effacé, jamais un fichier rempli).
  Au démarrage, ceux qu'un plantage a laissés le sont aussi, et seulement
  eux : un fichier final non vide n'est jamais touché.

## Fenêtre de fin (`crates/ui/ui/veloquin.slint`)

Bandeau sous la rangée, aligné sur la barre :

- fin : « Téléchargement terminé : nom », **OK** ouvre le dossier avec le
  fichier sélectionné (`explorer /select,` sous Windows, `xdg-open` sous
  Linux) ;
- échec : cause en clair (lien à usage unique, réseau, disque,
  formulaire, erreur du serveur).

La croix ferme le bandeau. Plusieurs fins arrivent l'une après l'autre. En
mode secours, le bandeau passe dans la fenêtre des suggestions, au-dessus
de la WebView.

## Cube de téléchargement

Pendant un téléchargement, un cube de 4 × 4 petits carrés apparaît juste
après l'icône « moteur » (choix de ChatCarbo, 7 décembre 2026). Les carrés se
remplissent en turquoise (#00C9AE) avec l'avancement global de tous les
téléchargements (1 carré ≈ 6 %). Si la taille est inconnue (pas de
`Content-Length`, ou mode WebView2), une traînée de carrés tourne. Au
survol : nom du fichier et pourcentage (« 3 téléchargements : 45 % » s'il y
en a plusieurs). Un clic ouvre le dossier Téléchargements. Le cube disparaît
à la fin, quand le bandeau de fin s'affiche.

## Mode secours (WebView2)

WebView2 télécharge lui-même (cookies de session, formulaires, `blob:`),
sans son panneau (`DownloadStarting`, `Handled`), dans le dossier
Téléchargements. WebView2 **écrase** le chemin qu'on lui donne s'il existe
(documentation de `ResultFilePath`) : Veloquin réserve donc le nom avant,
par un fichier vide créé avec `create_new` (`veloquin_webview::reserve_path`),
et refuse le téléchargement sans nom libre. Un téléchargement qui échoue ou
qui est annulé (bascule, fermeture) rend son nom : le fichier vide est
effacé, jamais un fichier rempli. La marque « venu d'Internet » est posée
par Chromium lui-même. Veloquin affiche la même fenêtre de fin.

## Reste à faire

- Navigation vers une adresse `blob:` sans attribut `download`, `blob:` de
  Worker (v1.1).
