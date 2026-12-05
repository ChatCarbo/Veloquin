/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Favoris : seule donnée personnelle écrite sur disque (spec, « Stockage
//! des favoris »).
//!
//! Format du fichier : l'en-tête magique `VLQB`, la version du format sur
//! deux octets (petit-boutiste), puis la liste sérialisée avec `postcard`.
//! Écriture atomique : fichier temporaire, puis renommage.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::fuzzy;

const MAGIC: &[u8; 4] = b"VLQB";
const FORMAT_VERSION: u16 = 1;

/// Nombre maximal de suggestions sous la barre.
pub const MAX_SUGGESTIONS: usize = 6;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    /// Secondes depuis l'époque Unix.
    pub added: u64,
    /// Nombre d'ouvertures depuis la barre, pour départager les suggestions.
    pub opens: u32,
}

/// Une suggestion : l'index du favori et la force de la correspondance,
/// entre 0 (faible) et 1 (exacte). La barre en tire la luminosité du texte.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Suggestion {
    pub index: usize,
    pub strength: f32,
}

#[derive(Debug)]
pub enum BookmarkError {
    Io(io::Error),
    /// Le fichier ne commence pas par `VLQB` : ce n'est pas un fichier de
    /// favoris Veloquin.
    NotABookmarkFile,
    /// Fichier écrit par une version plus récente de Veloquin.
    UnknownVersion(u16),
    Corrupted(postcard::Error),
}

impl std::fmt::Display for BookmarkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::NotABookmarkFile => f.write_str("pas un fichier de favoris Veloquin"),
            Self::UnknownVersion(version) => write!(f, "version de format inconnue : {version}"),
            Self::Corrupted(error) => write!(f, "fichier de favoris illisible : {error}"),
        }
    }
}

impl std::error::Error for BookmarkError {}

impl From<io::Error> for BookmarkError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Les favoris, chargés en RAM au démarrage.
#[derive(Debug, Default)]
pub struct Bookmarks {
    items: Vec<Bookmark>,
    /// `None` : rien n'est jamais écrit (tests, ou pas de dossier de données).
    path: Option<PathBuf>,
}

impl Bookmarks {
    /// Favoris en mémoire seulement.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Charge le fichier s'il existe. Un fichier absent donne une liste vide.
    pub fn load(path: PathBuf) -> Result<Self, BookmarkError> {
        let items = match fs::read(&path) {
            Ok(bytes) => decode(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            items,
            path: Some(path),
        })
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&Bookmark> {
        self.items.get(index)
    }

    pub fn contains(&self, url: &str) -> bool {
        self.position(url).is_some()
    }

    fn position(&self, url: &str) -> Option<usize> {
        let url = normalize(url);
        self.items.iter().position(|b| normalize(&b.url) == url)
    }

    /// Ajoute la page si elle n'y est pas, la retire sinon (clic sur
    /// l'étoile). Retourne `true` si la page est maintenant en favori.
    pub fn toggle(&mut self, url: &str, title: &str) -> Result<bool, BookmarkError> {
        let now_bookmarked = match self.position(url) {
            Some(index) => {
                self.items.remove(index);
                false
            }
            None => {
                let title = title.trim();
                self.items.push(Bookmark {
                    url: url.to_owned(),
                    title: if title.is_empty() { url } else { title }.to_owned(),
                    added: now(),
                    opens: 0,
                });
                true
            }
        };
        self.save()?;
        Ok(now_bookmarked)
    }

    /// Compte une ouverture depuis la barre.
    pub fn record_open(&mut self, index: usize) -> Result<(), BookmarkError> {
        if let Some(bookmark) = self.items.get_mut(index) {
            bookmark.opens = bookmark.opens.saturating_add(1);
            self.save()?;
        }
        Ok(())
    }

    /// Favoris qui correspondent à la saisie, du meilleur au plus faible,
    /// `MAX_SUGGESTIONS` au plus.
    pub fn suggest(&self, query: &str) -> Vec<Suggestion> {
        let query = query.trim();
        if query.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(Suggestion, u32)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, bookmark)| {
                let strength = fuzzy::score(query, &bookmark.title, &bookmark.url)?;
                Some((Suggestion { index, strength }, bookmark.opens))
            })
            .collect();
        found.sort_by(|(a, a_opens), (b, b_opens)| {
            b.strength
                .total_cmp(&a.strength)
                .then(b_opens.cmp(a_opens))
                .then(a.index.cmp(&b.index))
        });
        found.truncate(MAX_SUGGESTIONS);
        found.into_iter().map(|(s, _)| s).collect()
    }

    fn save(&self) -> Result<(), BookmarkError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        write_atomically(path, &encode(&self.items)?)?;
        Ok(())
    }
}

/// `https://exemple.fr/` et `https://exemple.fr` désignent la même page.
fn normalize(url: &str) -> &str {
    url.strip_suffix('/').unwrap_or(url)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn encode(items: &[Bookmark]) -> Result<Vec<u8>, BookmarkError> {
    let mut bytes = Vec::with_capacity(64 + items.len() * 96);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    let body = postcard::to_allocvec(items).map_err(BookmarkError::Corrupted)?;
    bytes.extend_from_slice(&body);
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> Result<Vec<Bookmark>, BookmarkError> {
    let Some(rest) = bytes.strip_prefix(MAGIC) else {
        return Err(BookmarkError::NotABookmarkFile);
    };
    let (version, body) = rest
        .split_at_checked(2)
        .ok_or(BookmarkError::NotABookmarkFile)?;
    let version = u16::from_le_bytes([version[0], version[1]]);
    match version {
        1 => postcard::from_bytes(body).map_err(BookmarkError::Corrupted),
        other => Err(BookmarkError::UnknownVersion(other)),
    }
}

fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("tmp");
    {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Bookmarks {
        let mut b = Bookmarks::in_memory();
        b.toggle("https://github.com/", "GitHub").unwrap();
        b.toggle("https://fr.wikipedia.org/", "Wikipédia").unwrap();
        b.toggle("https://doc.rust-lang.org/book/", "The Rust Book")
            .unwrap();
        b
    }

    #[test]
    fn etoile_ajoute_puis_retire() {
        let mut b = Bookmarks::in_memory();
        assert!(b.toggle("https://servo.org/", "Servo").unwrap());
        assert!(b.contains("https://servo.org"));
        assert!(!b.toggle("https://servo.org", "Servo").unwrap());
        assert!(b.is_empty());
    }

    #[test]
    fn titre_vide_remplace_par_l_adresse() {
        let mut b = Bookmarks::in_memory();
        b.toggle("https://servo.org/", "  ").unwrap();
        assert_eq!(b.get(0).unwrap().title, "https://servo.org/");
    }

    #[test]
    fn gh_trouve_github() {
        let b = sample();
        let s = b.suggest("gh");
        assert_eq!(b.get(s[0].index).unwrap().title, "GitHub");
    }

    #[test]
    fn exact_plus_fort_que_approximatif() {
        let b = sample();
        let exact = b.suggest("github")[0].strength;
        let weak = b.suggest("gh")[0].strength;
        assert!(exact > weak, "{exact} <= {weak}");
        assert!(exact >= 0.95);
    }

    #[test]
    fn aucune_correspondance() {
        assert!(sample().suggest("zzzz").is_empty());
        assert!(sample().suggest("  ").is_empty());
    }

    #[test]
    fn six_au_plus() {
        let mut b = Bookmarks::in_memory();
        for i in 0..20 {
            b.toggle(&format!("https://site{i}.fr/"), &format!("Site {i}"))
                .unwrap();
        }
        assert_eq!(b.suggest("site").len(), MAX_SUGGESTIONS);
    }

    #[test]
    fn ouvertures_departagent() {
        let mut b = Bookmarks::in_memory();
        b.toggle("https://a.fr/", "Exemple").unwrap();
        b.toggle("https://b.fr/", "Exemple").unwrap();
        b.record_open(1).unwrap();
        assert_eq!(b.suggest("exemple")[0].index, 1);
    }

    #[test]
    fn fichier_aller_retour() {
        let dir = std::env::temp_dir().join(format!("veloquin-test-{}", std::process::id()));
        let path = dir.join("bookmarks.vlqb");
        let _ = fs::remove_file(&path);
        {
            let mut b = Bookmarks::load(path.clone()).unwrap();
            assert!(b.is_empty());
            b.toggle("https://servo.org/", "Servo").unwrap();
        }
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"VLQB");
        assert_eq!(&bytes[4..6], &1u16.to_le_bytes());
        let b = Bookmarks::load(path.clone()).unwrap();
        assert_eq!(b.get(0).unwrap().title, "Servo");
        assert!(!path.with_extension("tmp").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn fichier_etranger_refuse() {
        assert!(matches!(
            decode(b"PK\x03\x04"),
            Err(BookmarkError::NotABookmarkFile)
        ));
        assert!(matches!(
            decode(b"VLQB\x09\x00"),
            Err(BookmarkError::UnknownVersion(9))
        ));
    }
}
