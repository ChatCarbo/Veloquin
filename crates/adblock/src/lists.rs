/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Listes de filtres sur disque et leur mise à jour.
//!
//! Dossier : `%LOCALAPPDATA%\Veloquin\filters` sous Windows,
//! `~/.local/share/veloquin/filters` sous Linux (choisi par l'application).
//! Il contient les listes brutes telles que téléchargées et le moteur
//! compilé (`engine.dat`). Ce sont des données publiques, sans rien de
//! personnel : c'est une des exceptions prévues à la règle « aucune trace
//! conservée ». Les listes ne sont pas livrées avec le binaire : elles sont
//! téléchargées au premier lancement (obligation de licence notée dans la
//! spec), puis rafraîchies une fois par jour au plus, en arrière-plan.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::AdBlocker;

/// Une liste de filtres au format EasyList.
pub struct FilterList {
    pub name: &'static str,
    pub url: &'static str,
    /// Copie publiée par l'équipe EasyList sur GitHub, essayée si le site
    /// principal ne répond pas (réseau d'entreprise, panne).
    pub mirror: &'static str,
    file: &'static str,
}

/// EasyList (pubs) et EasyPrivacy (pisteurs). Pas de listes régionales en
/// v1.0, faute de réglages.
pub const LISTS: [FilterList; 2] = [
    FilterList {
        name: "EasyList",
        url: "https://easylist.to/easylist/easylist.txt",
        mirror: "https://raw.githubusercontent.com/easylist/easylist/gh-pages/easylist.txt",
        file: "easylist.txt",
    },
    FilterList {
        name: "EasyPrivacy",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        mirror: "https://raw.githubusercontent.com/easylist/easylist/gh-pages/easyprivacy.txt",
        file: "easyprivacy.txt",
    },
];

/// Âge au-delà duquel une liste est retéléchargée.
pub const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

const ENGINE_FILE: &str = "engine.dat";

/// Dossier des listes et du moteur compilé.
pub struct FilterStore {
    dir: PathBuf,
}

impl FilterStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Moteur compilé lors d'un lancement précédent, s'il existe et se relit.
    pub fn load(&self) -> Option<AdBlocker> {
        let start = Instant::now();
        let bytes = std::fs::read(self.dir.join(ENGINE_FILE)).ok()?;
        let blocker = AdBlocker::deserialize(&bytes)?;
        log::info!(
            "filtres chargés en {} ms ({} Ko)",
            start.elapsed().as_millis(),
            bytes.len() / 1024
        );
        Some(blocker)
    }

    /// Met à jour les listes trop vieilles avec `fetch` (adresse → texte),
    /// puis recompile le moteur si une liste a changé ou si `have_engine` est
    /// faux. Renvoie le nouveau moteur, déjà enregistré sur disque.
    ///
    /// Bloquant (réseau, compilation) : à appeler hors du thread principal.
    pub fn refresh(
        &self,
        have_engine: bool,
        fetch: impl Fn(&str) -> Result<String, String>,
    ) -> Option<AdBlocker> {
        if let Err(error) = std::fs::create_dir_all(&self.dir) {
            log::warn!("{} : {error}", self.dir.display());
        }
        let mut changed = false;
        for list in &LISTS {
            let path = self.dir.join(list.file);
            if !is_stale(&path) {
                continue;
            }
            let fetched = fetch(list.url)
                .and_then(|text| validate(list, text))
                .or_else(|error| {
                    log::info!("{} : {error}, essai du miroir", list.name);
                    fetch(list.mirror).and_then(|text| validate(list, text))
                });
            match fetched {
                Ok(text) => {
                    let old = std::fs::read_to_string(&path).ok();
                    changed |= old.as_deref() != Some(text.as_str());
                    // Réécrit même si rien n'a changé : la date du fichier
                    // dit quand la liste a été vérifiée.
                    if let Err(error) = write_atomically(&path, text.as_bytes()) {
                        log::warn!("{} non enregistrée : {error}", list.name);
                    }
                    log::info!("{} vérifiée ({} Ko)", list.name, text.len() / 1024);
                }
                Err(error) => log::warn!("{} non mise à jour : {error}", list.name),
            }
        }
        if !changed && have_engine {
            return None;
        }

        let texts: Vec<String> = LISTS
            .iter()
            .filter_map(|list| std::fs::read_to_string(self.dir.join(list.file)).ok())
            .collect();
        if texts.is_empty() {
            log::warn!("aucune liste de filtres disponible : blocage inactif");
            return None;
        }
        let start = Instant::now();
        let blocker = AdBlocker::compile(texts.iter().map(String::as_str));
        let bytes = blocker.serialize();
        log::info!(
            "filtres compilés en {} ms ({} Ko)",
            start.elapsed().as_millis(),
            bytes.len() / 1024
        );
        if let Err(error) = write_atomically(&self.dir.join(ENGINE_FILE), &bytes) {
            log::warn!("moteur de filtres non enregistré : {error}");
        }
        Some(blocker)
    }
}

/// Téléchargement d'une liste par `reqwest`, en dehors du réseau de Servo.
pub fn download(url: &str, user_agent: &str) -> Result<String, String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(user_agent)
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    response.text().map_err(|error| error.to_string())
}

fn is_stale(path: &Path) -> bool {
    let modified = std::fs::metadata(path).and_then(|m| m.modified());
    match modified {
        Ok(time) => SystemTime::now()
            .duration_since(time)
            .is_ok_and(|age| age > MAX_AGE),
        Err(_) => true,
    }
}

/// Refuse ce qui n'est pas une liste (page de portail Wi-Fi, erreur HTML).
fn validate(list: &FilterList, text: String) -> Result<String, String> {
    let head: String = text.chars().take(200).collect();
    if head.trim_start().starts_with("[Adblock Plus") {
        Ok(text)
    } else {
        Err(format!("{} : contenu inattendu", list.name))
    }
}

/// Écrit dans un fichier temporaire puis le renomme : jamais de fichier à
/// moitié écrit, même en cas de coupure.
fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use url::Url;

    use super::*;
    use crate::ResourceKind;

    const EASYLIST: &str = "[Adblock Plus 2.0]\n||ads.example^\n";
    const EASYPRIVACY: &str = "[Adblock Plus 2.0]\n||tracker.example^\n";

    fn fake(url: &str) -> Result<String, String> {
        Ok(if url.ends_with("easylist.txt") {
            EASYLIST
        } else {
            EASYPRIVACY
        }
        .to_owned())
    }

    fn blocks(blocker: &AdBlocker, url: &str) -> bool {
        let page = Url::parse("https://site.example.net/").unwrap();
        blocker.should_block(&Url::parse(url).unwrap(), Some(&page), ResourceKind::Script)
    }

    #[test]
    fn premier_lancement_puis_relecture() {
        let dir = tempfile::tempdir().unwrap();
        let store = FilterStore::new(dir.path().join("filters"));
        assert!(store.load().is_none());

        let blocker = store.refresh(false, fake).expect("moteur compilé");
        assert!(blocks(&blocker, "https://ads.example/a.js"));
        assert!(blocks(&blocker, "https://tracker.example/t.js"));

        let reloaded = store.load().expect("moteur relu");
        assert!(blocks(&reloaded, "https://ads.example/a.js"));

        // Listes fraîches et moteur présent : ni réseau ni recompilation.
        let calls = Cell::new(0);
        let counting = |url: &str| {
            calls.set(calls.get() + 1);
            fake(url)
        };
        assert!(store.refresh(true, counting).is_none());
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn hors_ligne_sans_listes() {
        let dir = tempfile::tempdir().unwrap();
        let store = FilterStore::new(dir.path().to_path_buf());
        assert!(store.refresh(false, |_| Err("hors ligne".into())).is_none());
    }

    #[test]
    fn page_html_refusee() {
        let dir = tempfile::tempdir().unwrap();
        let store = FilterStore::new(dir.path().to_path_buf());
        let portal = |_: &str| Ok("<html>Connectez-vous au Wi-Fi</html>".to_owned());
        assert!(store.refresh(false, portal).is_none());
        assert!(!dir.path().join("easylist.txt").exists());
    }

    #[test]
    fn moteur_corrompu_recompile_depuis_les_listes() {
        let dir = tempfile::tempdir().unwrap();
        let store = FilterStore::new(dir.path().to_path_buf());
        store.refresh(false, fake).unwrap();
        std::fs::write(dir.path().join(ENGINE_FILE), b"abime").unwrap();
        assert!(store.load().is_none());
        // Listes encore fraîches : recompilation sans réseau.
        let blocker = store
            .refresh(false, |_| Err("hors ligne".into()))
            .expect("recompilé");
        assert!(blocks(&blocker, "https://ads.example/a.js"));
    }
}
