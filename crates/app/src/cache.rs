/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Cache HTTP de Servo sur disque, jetable.
//!
//! Décision de ChatCarbo (2026-12-05) : un cache disque est permis, mais il
//! est effacé à la fermeture, et aussi au démarrage au cas où un plantage
//! aurait empêché le ménage. Il vit dans son propre dossier
//! (`%LOCALAPPDATA%\Veloquin\cache` sous Windows, `~/.cache/veloquin` sous
//! Linux), séparé du dossier des favoris, qui n'est jamais touché.

use std::path::PathBuf;
use std::time::Duration;

/// Nom du fichier SQLite que Servo crée (plus ses fichiers `-wal` et `-shm`).
const DATABASE: &str = "http-cache.sqlite3";

/// Taille maximale du cache : Servo l'élague au-delà.
pub const MAX_SIZE: u64 = 100 * 1024 * 1024;

/// Dossier réservé au cache, ou `None` si le système n'en donne pas.
pub fn dir() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "Veloquin"
    } else {
        "veloquin"
    };
    // Sous Windows on ajoute un sous-dossier : `cache_dir` y vaut
    // `%LOCALAPPDATA%`, partagé par toutes les applications.
    let dir = dirs::cache_dir()?.join(name);
    Some(if cfg!(windows) {
        dir.join("cache")
    } else {
        dir
    })
}

/// Efface le cache restant (plantage précédent) et prépare un dossier vide.
/// Renvoie le chemin de la base à donner à Servo, ou une chaîne vide pour
/// rester sans cache disque si le dossier est inutilisable.
pub fn prepare() -> String {
    let Some(dir) = dir() else {
        log::warn!("pas de dossier de cache : cache HTTP en mémoire seulement");
        return String::new();
    };
    wipe();
    match std::fs::create_dir_all(&dir) {
        Ok(()) => dir.join(DATABASE).to_string_lossy().into_owned(),
        Err(error) => {
            log::warn!(
                "{} : {error} ; cache HTTP en mémoire seulement",
                dir.display()
            );
            String::new()
        }
    }
}

/// Supprime tout le dossier du cache. Sous Windows, un fichier encore ouvert
/// par un thread de Servo qui s'arrête ne peut pas être supprimé : on réessaie
/// un court moment, puis on laisse le prochain démarrage finir le ménage.
pub fn wipe() {
    let Some(dir) = dir() else { return };
    for attempt in 0..10 {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => return,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) if attempt == 9 => {
                log::warn!("cache non effacé ({error}) : il le sera au prochain démarrage");
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}
