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
//!   stockage en mémoire), dans un dossier de données à nous
//!   ([`data_dir`]), effacé au démarrage, à chaque bascule et à la
//!   fermeture ;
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

/// Premier nom libre : « a.zip », « a (1).zip »…
pub fn unique_path(path: &std::path::Path) -> std::path::PathBuf {
    if !path.exists() {
        return path.to_owned();
    }
    let dir = path.parent().unwrap_or(std::path::Path::new(""));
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
    (1..1000)
        .map(|index| dir.join(format!("{stem} ({index}){extension}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or_else(|| path.to_owned())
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
    /// la page, et charge `url`. Le dossier de données doit avoir été vidé
    /// avant ([`wipe_data`]).
    pub fn new(parent: &Window, bounds: Bounds, url: &Url, hooks: Hooks) -> Result<Self, String> {
        #[cfg(windows)]
        return windows::Inner::new(parent, bounds, url, hooks).map(|inner| Self { inner });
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
    fn run_script(&self, script: String, callback: veloquin_core::ScriptCallback) {
        self.engine().run_script(script, callback);
    }
}

/// Dossier de données de la WebView : `%LOCALAPPDATA%\Veloquin\webview`
/// sous Windows. Jamais le dossier par défaut de WebView2 (à côté de
/// l'exécutable), jamais celui des favoris.
pub fn data_dir() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "Veloquin"
    } else {
        "veloquin"
    };
    Some(dirs::data_local_dir()?.join(name).join("webview"))
}

/// Efface le dossier de données de la WebView. Les processus de WebView2
/// mettent un moment à se fermer après la WebView et gardent leurs fichiers
/// ouverts jusque-là : on réessaie pendant `patience`, puis on laisse le
/// prochain démarrage finir le ménage. Retourne `true` si tout est effacé.
pub fn wipe_data(patience: Duration) -> bool {
    let Some(dir) = data_dir() else {
        return true;
    };
    let step = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    loop {
        match std::fs::remove_dir_all(&dir) {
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

/// Efface le dossier de données dans un thread à part, sans bloquer
/// l'interface (après une bascule vers Servo).
pub fn wipe_data_later() {
    let spawned = std::thread::Builder::new()
        .name("veloquin-webview-menage".into())
        .spawn(|| {
            wipe_data(Duration::from_secs(15));
        });
    if let Err(error) = spawned {
        log::warn!("effacement de la WebView impossible : {error}");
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
