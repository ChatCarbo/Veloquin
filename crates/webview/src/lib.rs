/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Moteur de secours de Veloquin : la WebView du système, par la crate wry.
//!
//! Servo reste le moteur par défaut, à chaque lancement. L'utilisateur peut
//! basculer sur la WebView du système (WebView2 sous Windows) par l'icône
//! « moteur » de la rangée, quand un site ne marche pas avec Servo. Rien ne
//! bascule jamais tout seul.
//!
//! Ce que Veloquin garde en mode secours :
//!
//! - aucune trace : la WebView tourne en mode InPrivate (cookies, cache et
//!   stockage en mémoire), dans un dossier de données à nous, propre à
//!   chaque bascule ([`data_root`]) : effacé quand la WebView se ferme, au
//!   démarrage et à la fermeture de Veloquin ;
//! - le blocage pub : chaque requête passe par `WebResourceRequested` et le
//!   même moteur de filtres que pour Servo ; les filtres cosmétiques sont
//!   injectés par script ;
//! - le nettoyage des liens de pistage, avant chaque navigation ;
//! - les nouvelles fenêtres : seulement après un clic, ouvertes dans
//!   l'onglet unique ;
//! - les raccourcis de Veloquin (Ctrl+L, Ctrl+D, zoom…), que la WebView
//!   attraperait sinon.
//!
//! La WebView est une fenêtre native posée sous la rangée : l'interface
//! Slint ne peut pas la recouvrir. Les suggestions de la barre s'ouvrent
//! donc dans une petite fenêtre à part ([`popup_attributes`]).

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use url::Url;
pub use veloquin_core::ResourceKind;
use winit::window::{Window, WindowAttributes};

#[cfg(windows)]
mod windows;

/// Ce que la WebView signale à l'application. Toujours livré sur le thread
/// de l'interface, depuis la boucle de messages du système : l'application
/// le met en file et le traite au tour suivant.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    UrlChanged(Url),
    TitleChanged(String),
    LoadStarted,
    /// Le `<head>` est lu (DOMContentLoaded) : moment d'injecter les filtres
    /// cosmétiques.
    HeadParsed,
    LoadFinished,
    /// Précédent ou Suivant a pu changer d'état.
    HistoryChanged,
    /// À charger dans l'onglet unique : lien nettoyé de ses paramètres de
    /// pistage, ou nouvelle fenêtre ouverte par un clic.
    Open(Url),
    /// Raccourci de Veloquin pressé pendant que la page avait le clavier.
    Shortcut(Shortcut),
    /// La page a pris le clavier (clic dans la page).
    Focused,
    /// Taille d'affichage changée par la WebView (Ctrl + molette).
    ZoomChanged(f32),
    /// Un téléchargement commence : nom du fichier. WebView2 télécharge
    /// lui-même, sans son panneau, dans le dossier Téléchargements.
    DownloadStarted(String),
    /// Fin d'un téléchargement : fichier enregistré (`ok`), ou échec.
    DownloadEnded {
        name: String,
        path: Option<std::path::PathBuf>,
        ok: bool,
    },
}

/// Réserve le premier nom libre (« a.zip », « a (1).zip »…) en y créant un
/// fichier vide, de façon atomique (`create_new`) : deux téléchargements
/// simultanés n'obtiennent jamais le même nom, et un fichier existant n'est
/// jamais écrasé. WebView2 écrit ensuite le fichier téléchargé à la place de
/// ce fichier vide, qui est à nous.
///
/// `None` si aucun nom n'est libre (ou si le dossier est inutilisable) : le
/// téléchargement est alors refusé.
pub fn reserve_path(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let dir = path.parent().unwrap_or(std::path::Path::new(""));
    if let Err(error) = std::fs::create_dir_all(dir) {
        log::warn!("{} : {error}", dir.display());
        return None;
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    let cut = [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"]
        .iter()
        .find(|compound| lower.ends_with(*compound) && name.len() > compound.len())
        .map(|compound| name.len() - compound.len())
        .or_else(|| name.rfind('.').filter(|&cut| cut > 0))
        .unwrap_or(name.len());
    let (stem, extension) = name.split_at(cut);
    let candidates = std::iter::once(path.to_owned())
        .chain((1..1000).map(|index| dir.join(format!("{stem} ({index}){extension}"))));
    for candidate in candidates {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Some(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                log::warn!("{} : {error}", candidate.display());
                return None;
            }
        }
    }
    log::warn!("aucun nom libre pour {}", path.display());
    None
}

/// Efface un fichier réservé par [`reserve_path`] quand le téléchargement
/// n'a pas abouti, seulement s'il est encore vide (donc à nous).
pub fn release_reserved(path: &std::path::Path) {
    if std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() == 0) {
        let _ = std::fs::remove_file(path);
    }
}

/// Raccourcis de Veloquin que la WebView laisse passer à l'application.
/// Les autres (F5, Ctrl+R, Alt+← et Alt+→) sont gérés par la WebView
/// elle-même.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    /// Ctrl+L, Alt+D ou F6.
    FocusBar,
    /// Ctrl+D.
    ToggleStar,
    /// Ctrl+= ou Ctrl++ (Ctrl + molette reste à la WebView, voir
    /// [`Event::ZoomChanged`]).
    ZoomIn,
    /// Ctrl+−.
    ZoomOut,
    /// Ctrl+0.
    ZoomReset,
}

/// Décide du sort d'une requête : `true` = bloquée. Arguments : l'adresse
/// demandée, la page qui la demande, le type de ressource.
pub type BlockFn = dyn Fn(&Url, Option<&Url>, ResourceKind) -> bool;

/// Ce que l'application branche sur la WebView.
#[derive(Clone)]
pub struct Hooks {
    pub should_block: Rc<BlockFn>,
    /// Adresse sans paramètres de pistage, ou `None` si elle est propre.
    pub clean_url: fn(&Url) -> Option<Url>,
    /// Reçoit les événements (voir [`Event`]).
    pub on_event: Rc<dyn Fn(Event)>,
}

/// Rectangle de la page dans la fenêtre, en pixels physiques.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// La page affichée par la WebView du système.
pub struct SystemWebView {
    #[cfg(windows)]
    inner: windows::Inner,
    #[cfg(not(windows))]
    inner: std::convert::Infallible,
    /// Déclaré après `inner` : la WebView est lâchée d'abord, puis son
    /// dossier est effacé (voir [`SessionDir`]). Gardé pour son `Drop`.
    _data: SessionDir,
}

impl SystemWebView {
    /// La WebView du système est-elle utilisable ici ? Sous Windows, il faut
    /// le runtime WebView2 (fourni avec Windows 11 et les Windows 10 à jour).
    pub fn is_available() -> bool {
        #[cfg(windows)]
        return windows::runtime_version().is_some();
        #[cfg(not(windows))]
        false
    }

    /// Crée la WebView comme fenêtre enfant de `parent`, à l'emplacement de
    /// la page, et charge `url`. Chaque WebView a son propre dossier de
    /// données, tout neuf, effacé quand elle est lâchée.
    pub fn new(parent: &Window, bounds: Bounds, url: &Url, hooks: Hooks) -> Result<Self, String> {
        #[cfg(windows)]
        {
            let data = SessionDir::create()?;
            let inner = windows::Inner::new(parent, bounds, url, hooks, data.path())?;
            Ok(Self { inner, _data: data })
        }
        #[cfg(not(windows))]
        {
            let _ = (parent, bounds, url, hooks);
            Err("pas encore de WebView de secours sur cette plateforme".into())
        }
    }

    /// Place la page (fenêtre redimensionnée, rangée changée).
    pub fn set_bounds(&self, bounds: Bounds) {
        #[cfg(windows)]
        self.inner.set_bounds(bounds);
        #[cfg(not(windows))]
        {
            let _ = bounds;
            match self.inner {}
        }
    }

    /// Rend le clavier à la fenêtre de Veloquin (barre d'adresse).
    pub fn focus_parent(&self) {
        #[cfg(windows)]
        self.inner.focus_parent();
        #[cfg(not(windows))]
        match self.inner {}
    }

    #[cfg(windows)]
    fn engine(&self) -> &dyn veloquin_core::Engine {
        &self.inner
    }

    #[cfg(not(windows))]
    fn engine(&self) -> &dyn veloquin_core::Engine {
        match self.inner {}
    }
}

impl veloquin_core::Engine for SystemWebView {
    fn kind(&self) -> veloquin_core::EngineKind {
        veloquin_core::EngineKind::System
    }
    fn url(&self) -> Option<Url> {
        self.engine().url()
    }
    fn load(&self, url: &Url) {
        self.engine().load(url);
    }
    fn reload(&self) {
        self.engine().reload();
    }
    fn can_go_back(&self) -> bool {
        self.engine().can_go_back()
    }
    fn can_go_forward(&self) -> bool {
        self.engine().can_go_forward()
    }
    fn go_back(&self) {
        self.engine().go_back();
    }
    fn go_forward(&self) {
        self.engine().go_forward();
    }
    fn zoom(&self) -> f32 {
        self.engine().zoom()
    }
    fn set_zoom(&self, zoom: f32) {
        self.engine().set_zoom(zoom);
    }
    fn set_focused(&self, focused: bool) {
        self.engine().set_focused(focused);
    }
    fn set_hidden(&self, hidden: bool) {
        self.engine().set_hidden(hidden);
    }
    fn run_script(&self, script: String, callback: veloquin_core::ScriptCallback) {
        self.engine().run_script(script, callback);
    }
}

/// Dossier racine des données de la WebView :
/// `%LOCALAPPDATA%\Veloquin\webview` sous Windows. Jamais le dossier par
/// défaut de WebView2 (à côté de l'exécutable), jamais celui des favoris.
///
/// Chaque WebView travaille dans un sous-dossier à elle ([`SessionDir`]) :
/// le ménage d'une ancienne WebView, qui peut durer quelques secondes, ne
/// touche jamais les fichiers de la suivante.
pub fn data_root() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "Veloquin"
    } else {
        "veloquin"
    };
    Some(dirs::data_local_dir()?.join(name).join("webview"))
}

/// Dossier de données d'une seule WebView, sous [`data_root`], au nom
/// unique. Quand il est lâché (après la WebView), il est effacé dans un
/// thread à part, sans bloquer l'interface.
struct SessionDir {
    path: PathBuf,
}

impl SessionDir {
    /// Crée un dossier neuf. Échoue (et la WebView n'est pas créée) si le
    /// dossier racine est introuvable ou si le nom est déjà pris.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn create() -> Result<Self, String> {
        let root = data_root().ok_or("pas de dossier de données pour la WebView")?;
        Self::create_in(&root)
    }

    fn create_in(root: &std::path::Path) -> Result<Self, String> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        std::fs::create_dir_all(root).map_err(|error| format!("{}: {error}", root.display()))?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or_default();
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("session-{}-{nanos}-{count}", std::process::id()));
        // `create_dir` (et non `create_dir_all`) : échoue si le dossier
        // existe déjà, donc jamais deux WebView dans le même.
        std::fs::create_dir(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(Self { path })
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for SessionDir {
    fn drop(&mut self) {
        let path = self.path.clone();
        let spawned = std::thread::Builder::new()
            .name("veloquin-webview-menage".into())
            .spawn(move || {
                remove_dir_patiently(&path, Duration::from_secs(15));
            });
        if let Err(error) = spawned {
            log::warn!("effacement de la WebView impossible : {error}");
        }
    }
}

/// Efface tout le dossier des données de la WebView, toutes sessions
/// confondues : au démarrage (plantage précédent) et à la fermeture, quand
/// aucune WebView n'est ouverte. Les processus de WebView2 mettent un moment
/// à se fermer après la WebView et gardent leurs fichiers ouverts jusque-là :
/// on réessaie pendant `patience`, puis on laisse le prochain démarrage finir
/// le ménage.
///
/// Retourne `true` seulement si le dossier est effacé (ou n'existait pas) ;
/// `false` s'il reste des fichiers ou si son emplacement est inconnu.
pub fn wipe_data(patience: Duration) -> bool {
    let Some(root) = data_root() else {
        log::warn!("dossier de la WebView introuvable : rien d'effacé");
        return false;
    };
    remove_dir_patiently(&root, patience)
}

fn remove_dir_patiently(dir: &std::path::Path, patience: Duration) -> bool {
    let step = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    loop {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            Err(error) if waited >= patience => {
                log::warn!(
                    "{} non effacé ({error}) : il le sera au prochain démarrage",
                    dir.display()
                );
                return false;
            }
            Err(_) => {
                std::thread::sleep(step);
                waited += step;
            }
        }
    }
}

/// Attributs de la petite fenêtre des suggestions en mode secours : sans
/// bord, hors de la barre des tâches, rattachée à la fenêtre principale
/// (toujours au-dessus d'elle, réduite avec elle), cachée au départ.
pub fn popup_attributes(owner: &Window) -> WindowAttributes {
    let attributes = Window::default_attributes()
        .with_title("Veloquin")
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(false)
        .with_active(false);
    #[cfg(windows)]
    return windows::popup_attributes(owner, attributes);
    #[cfg(not(windows))]
    {
        let _ = owner;
        attributes
    }
}

/// Montre ou cache la fenêtre des suggestions sans lui donner le clavier :
/// il doit rester dans la barre d'adresse.
pub fn show_popup(popup: &Window, visible: bool) {
    #[cfg(windows)]
    windows::show_popup(popup, visible);
    #[cfg(not(windows))]
    popup.set_visible(visible);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chaque_session_a_son_dossier() {
        let root = tempfile::tempdir().unwrap();
        let first = SessionDir::create_in(root.path()).unwrap();
        let second = SessionDir::create_in(root.path()).unwrap();
        assert_ne!(first.path(), second.path());
        assert!(first.path().is_dir() && second.path().is_dir());
    }

    #[test]
    fn le_menage_d_une_session_epargne_la_suivante() {
        let root = tempfile::tempdir().unwrap();
        let old = SessionDir::create_in(root.path()).unwrap();
        let old_path = old.path().to_owned();
        std::fs::write(old_path.join("cookies"), b"x").unwrap();
        let new = SessionDir::create_in(root.path()).unwrap();
        std::fs::write(new.path().join("cookies"), b"y").unwrap();
        drop(old);
        // Le ménage tourne dans un thread : on lui laisse un instant.
        for _ in 0..50 {
            if !old_path.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!old_path.exists());
        assert_eq!(std::fs::read(new.path().join("cookies")).unwrap(), b"y");
    }

    #[test]
    fn noms_reserves_sans_ecraser() {
        let dir = tempfile::tempdir().unwrap();
        let wanted = dir.path().join("a.tar.gz");
        std::fs::write(&wanted, b"existant").unwrap();
        let first = reserve_path(&wanted).unwrap();
        let second = reserve_path(&wanted).unwrap();
        assert_eq!(first, dir.path().join("a (1).tar.gz"));
        assert_eq!(second, dir.path().join("a (2).tar.gz"));
        // Le fichier existant n'est pas touché.
        assert_eq!(std::fs::read(&wanted).unwrap(), b"existant");
        // Un réservé encore vide est effacé, un fichier rempli jamais.
        release_reserved(&first);
        assert!(!first.exists());
        release_reserved(&wanted);
        assert!(wanted.exists());
    }

    #[test]
    fn refus_quand_aucun_nom_n_est_libre() {
        let dir = tempfile::tempdir().unwrap();
        let wanted = dir.path().join("plein.bin");
        std::fs::write(&wanted, b"x").unwrap();
        for index in 1..1000 {
            std::fs::write(dir.path().join(format!("plein ({index}).bin")), b"x").unwrap();
        }
        assert_eq!(reserve_path(&wanted), None);
    }

    #[test]
    fn effacement_d_un_dossier_absent() {
        let root = tempfile::tempdir().unwrap();
        assert!(remove_dir_patiently(
            &root.path().join("absent"),
            Duration::ZERO
        ));
    }
}
