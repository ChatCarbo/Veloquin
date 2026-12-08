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

use std::io::{Read as _, Write as _};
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

/// Taille maximale d'une liste téléchargée. EasyList et EasyPrivacy font
/// quelques Mo ; au-delà, c'est autre chose qu'une liste.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Nombre minimal de règles d'une liste acceptée. EasyList en compte plus de
/// 50 000, EasyPrivacy plus de 30 000 : une liste presque vide est une
/// réponse cassée, pas une mise à jour.
const MIN_RULES: usize = 1_000;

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
        // Le moteur est compilé depuis ce qui est en mémoire : la liste
        // téléchargée si elle est valide, sinon celle du disque. Une
        // écriture ratée n'empêche donc pas d'utiliser la nouvelle liste, et
        // ne mélange jamais un ancien fichier avec une nouvelle décision.
        let mut changed = false;
        let mut texts = Vec::with_capacity(LISTS.len());
        for list in &LISTS {
            let path = self.dir.join(list.file);
            let old = std::fs::read_to_string(&path).ok();
            if !is_stale(&path) {
                texts.extend(old);
                continue;
            }
            let fetched = fetch(list.url)
                .and_then(|text| validate(list, text, old.as_deref()))
                .or_else(|error| {
                    log::info!("{} : {error}, essai du miroir", list.name);
                    fetch(list.mirror).and_then(|text| validate(list, text, old.as_deref()))
                });
            match fetched {
                Ok(text) => {
                    changed |= old.as_deref() != Some(text.as_str());
                    // Réécrit même si rien n'a changé : la date du fichier
                    // dit quand la liste a été vérifiée. En cas d'échec, la
                    // date reste ancienne : nouvel essai au prochain
                    // lancement.
                    if let Err(error) = write_atomically(&path, text.as_bytes()) {
                        log::warn!("{} non enregistrée : {error}", list.name);
                    }
                    log::info!("{} vérifiée ({} Ko)", list.name, text.len() / 1024);
                    texts.push(text);
                }
                Err(error) => {
                    // L'ancienne liste, si elle existe, reste en service.
                    log::warn!("{} non mise à jour : {error}", list.name);
                    texts.extend(old);
                }
            }
        }
        if !changed && have_engine {
            return None;
        }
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
/// HTTPS de bout en bout (redirections comprises, cinq au plus) et taille
/// bornée à [`MAX_BYTES`].
pub fn download(url: &str, user_agent: &str) -> Result<String, String> {
    let redirects = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            attempt.error("trop de redirections")
        } else if attempt.url().scheme() != "https" {
            attempt.error("redirection hors HTTPS")
        } else {
            attempt.follow()
        }
    });
    let client = reqwest::blocking::Client::builder()
        .user_agent(user_agent)
        .timeout(Duration::from_secs(60))
        .https_only(true)
        .redirect(redirects)
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_BYTES)
    {
        return Err("réponse trop volumineuse".into());
    }
    read_bounded(response)
}

/// Lit au plus [`MAX_BYTES`] (après décompression) ; au-delà, refuse.
fn read_bounded(reader: impl std::io::Read) -> Result<String, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("réponse trop volumineuse".into());
    }
    String::from_utf8(bytes).map_err(|_| "texte illisible (pas de l'UTF-8)".into())
}

/// Liste à retélécharger : absente, trop vieille, ou datée du futur (horloge
/// changée) : dans le doute, on vérifie.
fn is_stale(path: &Path) -> bool {
    let modified = std::fs::metadata(path).and_then(|m| m.modified());
    match modified {
        Ok(time) => !SystemTime::now()
            .duration_since(time)
            .is_ok_and(|age| age <= MAX_AGE),
        Err(_) => true,
    }
}

/// Nombre de règles : lignes qui ne sont ni vides, ni commentaires (`!`),
/// ni en-têtes (`[`).
fn rule_count(text: &str) -> usize {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('!') && !line.starts_with('['))
        .count()
}

/// Refuse ce qui n'est pas une liste complète : page de portail Wi-Fi,
/// erreur HTML, liste vide ou coupée en route. `old` : la liste en service,
/// s'il y en a une ; une nouvelle version qui perd plus de la moitié de ses
/// règles est refusée, l'ancienne reste.
fn validate(list: &FilterList, text: String, old: Option<&str>) -> Result<String, String> {
    let head: String = text.chars().take(200).collect();
    if !head.trim_start().starts_with("[Adblock Plus") {
        return Err(format!("{} : contenu inattendu", list.name));
    }
    let rules = rule_count(&text);
    if rules < MIN_RULES {
        return Err(format!("{} : seulement {rules} règles", list.name));
    }
    if let Some(old) = old {
        let before = rule_count(old);
        if rules * 2 < before {
            return Err(format!(
                "{} : {rules} règles au lieu de {before}, liste tronquée ?",
                list.name
            ));
        }
    }
    Ok(text)
}

/// Écrit dans un fichier temporaire au nom unique, dans le même dossier,
/// puis le renomme : jamais de fichier à moitié écrit, même en cas de
/// coupure, ni deux écritures dans le même fichier temporaire.
fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use url::Url;

    use super::*;
    use crate::ResourceKind;

    /// Une liste plausible : en-tête, la règle voulue, et assez d'autres
    /// règles pour passer le seuil.
    fn list_with(rule: &str, extra: usize) -> String {
        let mut text = format!("[Adblock Plus 2.0]\n! Title: test\n{rule}\n");
        for index in 0..extra {
            text.push_str(&format!("||filler{index}.example^\n"));
        }
        text
    }

    fn fake(url: &str) -> Result<String, String> {
        Ok(if url.ends_with("easylist.txt") {
            list_with("||ads.example^", MIN_RULES)
        } else {
            list_with("||tracker.example^", MIN_RULES)
        })
    }

    /// Rend toutes les listes périmées, pour forcer une mise à jour.
    fn age_lists(dir: &Path) {
        let old = SystemTime::now() - MAX_AGE * 2;
        for list in &LISTS {
            let file = std::fs::File::options()
                .write(true)
                .open(dir.join(list.file))
                .unwrap();
            file.set_modified(old).unwrap();
        }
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

    #[test]
    fn liste_reduite_a_l_en_tete_refusee() {
        let dir = tempfile::tempdir().unwrap();
        let store = FilterStore::new(dir.path().to_path_buf());
        let empty = |_: &str| Ok("[Adblock Plus 2.0]\n".to_owned());
        assert!(store.refresh(false, empty).is_none());
        assert!(!dir.path().join("easylist.txt").exists());
    }

    #[test]
    fn liste_tronquee_refusee_l_ancienne_reste() {
        let dir = tempfile::tempdir().unwrap();
        let store = FilterStore::new(dir.path().to_path_buf());
        store.refresh(false, fake).unwrap();
        age_lists(dir.path());
        // Assez de règles pour le seuil, mais moins de la moitié d'avant.
        let big = |url: &str| {
            Ok(if url.ends_with("easylist.txt") {
                list_with("||ads.example^", 4 * MIN_RULES)
            } else {
                list_with("||tracker.example^", 4 * MIN_RULES)
            })
        };
        store.refresh(true, big).unwrap();
        age_lists(dir.path());
        let truncated = |_: &str| Ok(list_with("||autre.example^", MIN_RULES));
        // Rien d'accepté : le moteur en service est gardé.
        assert!(store.refresh(true, truncated).is_none());
        let kept = std::fs::read_to_string(dir.path().join("easylist.txt")).unwrap();
        assert!(kept.contains("||ads.example^"));
        // Sans moteur en mémoire : recompilé depuis les anciennes listes.
        let blocker = store.refresh(false, truncated).unwrap();
        assert!(blocks(&blocker, "https://ads.example/a.js"));
        assert!(!blocks(&blocker, "https://autre.example/a.js"));
    }

    // Unix seulement : Windows n'ouvre pas un dossier comme un fichier pour
    // en changer la date.
    #[cfg(unix)]
    #[test]
    fn ecriture_ratee_nouvelle_liste_quand_meme_en_service() {
        let dir = tempfile::tempdir().unwrap();
        let store = FilterStore::new(dir.path().to_path_buf());
        // Un dossier à la place du fichier : l'écriture échoue.
        // Daté d'avant-hier, pour que la liste soit à retélécharger.
        let blocking_dir = dir.path().join("easylist.txt");
        std::fs::create_dir(&blocking_dir).unwrap();
        std::fs::File::open(&blocking_dir)
            .unwrap()
            .set_modified(SystemTime::now() - MAX_AGE * 2)
            .unwrap();
        let blocker = store.refresh(false, fake).expect("moteur compilé");
        assert!(blocks(&blocker, "https://ads.example/a.js"));
        assert!(blocks(&blocker, "https://tracker.example/t.js"));
    }

    #[test]
    fn date_future_perimee() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("liste.txt");
        std::fs::write(&path, "x").unwrap();
        assert!(!is_stale(&path));
        let future = SystemTime::now() + Duration::from_secs(10 * 24 * 60 * 60);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(future)
            .unwrap();
        assert!(is_stale(&path));
    }

    #[test]
    fn taille_bornee() {
        let ok = vec![b'a'; 10];
        assert_eq!(read_bounded(ok.as_slice()).unwrap(), "aaaaaaaaaa");
        let big = std::io::repeat(b'a').take(MAX_BYTES + 10);
        assert!(read_bounded(big).is_err());
    }
}
