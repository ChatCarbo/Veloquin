# filters/

Les listes EasyList et EasyPrivacy ne sont pas livrées avec Veloquin : elles
sont téléchargées au premier lancement, puis vérifiées une fois par jour au
plus (`crates/adblock/src/lists.rs`). Elles sont rangées, avec le moteur
compilé, dans `%LOCALAPPDATA%\Veloquin\filters` sous Windows et
`~/.local/share/veloquin/filters` sous Linux.

Ce dossier reste vide dans le dépôt.
