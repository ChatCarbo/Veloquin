# Énergie et RAM (P4)

Ce que Veloquin fait pour consommer peu, ce qui reste à faire, et comment le
mesurer. Une page qui ne bouge pas ne doit rien coûter : ni processeur, ni
carte graphique.

## Ce que fait Veloquin

| Mesure | Effet | Depuis |
| :--- | :--- | :--- |
| Rendu à la demande | Pas de boucle à 60 images/s. La boucle dort (`ControlFlow::Wait`) jusqu'à un événement : nouvelle image de Servo, souris, clavier, minuteur de l'interface. Une page statique ne réveille rien. | P0 |
| Page en veille, fenêtre réduite | Servo : `WebView::hide()`. Minuteurs JS ralentis à 1 par seconde (préférence `js_timers_minimum_duration`), animations CSS et `requestAnimationFrame` arrêtés, plus aucune image. Veloquin ne dessine plus rien et l'interface ne réveille plus la boucle. Tout repart à la restauration. | P4 |
| WebView de secours en veille | WebView2 cachée (`IsVisible = false`) : Chromium ralentit lui-même les minuteurs et ne dessine plus. Elle rend en plus sa mémoire au système (`MemoryUsageTargetLevel = Low`, runtime 118 ou plus). | P4 |
| Curseur de la barre | Ne clignote plus quand la fenêtre n'a pas le clavier : avant, la barre réveillait Veloquin deux fois par seconde même en arrière-plan. | P4 |
| Allocateur mimalloc | Remplace l'allocateur du système pour tout le code Rust (Servo, Slint, Veloquin), par une copie modifiée de `servo-allocator` (voir `vendor/README.md`). Allocations courtes plus rapides, mémoire rendue au système par pages. | P4 |
| Indicateur de chargement | Ses carrés animés (25 images/s) ne tournent que pendant un chargement, et plus du tout fenêtre réduite. | P1 |
| Pages gardées pour Précédent | 2 au lieu de 20 (préférence `session_history_max_length`). | P1 |
| Cache HTTP sur disque | Moins de RAM que le cache en mémoire. Effacé à la fermeture et au démarrage (voir `docs/privacy.md`). | P1 |

La veille suit l'état de la fenêtre :

- **Windows** : fenêtre réduite (barre des tâches). Windows ne prévient pas
  winit quand une fenêtre est entièrement couverte par une autre : dans ce
  cas, la page continue de tourner.
- **Linux (X11)** : fenêtre réduite ou entièrement couverte.

La WebView fantôme des téléchargements n'est pas mise en veille : elle
travaille hors écran, avec un délai de 30 secondes, et doit finir même
fenêtre réduite.

## Pas fait en 0.7.0

| Prévu dans les specs | Pourquoi | Suite |
| :--- | :--- | :--- |
| Arrêt d'un script après 5 s | Servo 0.8 n'expose aucun réglage. Le rappel d'interruption de SpiderMonkey est privé à `servo-script`, la plus grosse crate de Servo : une copie modifiée serait lourde à suivre à chaque version. Une page qui boucle bloque sa page, mais pas l'interface de Veloquin, qui tourne sur un autre thread. | À revoir à la montée de Servo. |
| Rendu partiel (DirectComposition) | Veloquin recompose toute la fenêtre à chaque image. Ne redessiner que la zone changée demande à Servo et à `surfman` une présentation partielle (`eglSwapBuffersWithDamage` ou `eglPostSubBufferNV` sous ANGLE), absente de leur API. Les specs le classent en meilleur effort, possible en v1.1. | v1.1. |
| Limitation à 30 images/s sur batterie | Android seulement. | P6. |

## Mesurer

`tools/measure-energy.ps1`, joint au build Windows de la CI (dossier
`tools`), lance Veloquin sur trois pages locales et mesure les cibles
souples des specs :

```powershell
cd veloquin-windows-x86_64\tools
powershell -ExecutionPolicy Bypass -File .\measure-energy.ps1 -Exe ..\veloquin.exe
```

| Mesure | Page | Cible souple |
| :--- | :--- | :--- |
| Démarrage, jusqu'à l'apparition de la fenêtre | `energy-blank.html` | < 800 ms |
| RAM au repos (plage de travail) | `energy-blank.html` | ~80 Mo |
| RAM avec une page de texte | `energy-text.html` | < 150 Mo |
| Processeur et carte graphique au repos | `energy-text.html` | ~0 % |
| Minuteurs JS par seconde, fenêtre visible puis réduite | `energy-busy.html` | ~100, puis ≤ 1 |
| Processeur et carte graphique, fenêtre réduite | `energy-busy.html` | ~0 % |

Le processeur est donné en pourcentage d'un cœur. La carte graphique vient
des compteurs « GPU Engine » de Windows (moteur 3D), lus par WMI : absents
sur certains pilotes, la ligne est alors « non mesuré ». Un dépassement est
signalé, sans faire échouer le script : 80 Mo est une cible souple. Le pic
de RAM avec la WebView fantôme (< 250 Mo) se mesure à la main, pendant un
téléchargement qui passe par une page « votre téléchargement va
commencer ».

Pour une mesure stable : fermer les programmes lourds, lancer Veloquin une
fois avant (le premier lancement télécharge les listes de filtres), et
garder la même machine d'une version à l'autre.
