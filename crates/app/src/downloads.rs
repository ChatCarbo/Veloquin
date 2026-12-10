/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Téléchargements côté application : repérage dans Servo, fenêtre de fin.
//!
//! Servo 0.8 n'enregistre jamais un fichier : il essaie de l'afficher, et
//! montre « Unknown content type (…) » pour ce qu'il ne sait pas rendre
//! (zip, exe, pdf…). Deux repérages, avant et après coup :
//!
//! 1. Un lien dont l'extension annonce un fichier (`.zip`, `.exe`, `.pdf`…)
//!    est coupé dès la requête : `load_web_resource` répond « 204 No
//!    Content », ce qui annule la navigation (la page reste affichée), et
//!    le fichier part dans `veloquin-download`.
//! 2. Sinon (lien sans extension, redirection, `Content-Disposition`), la
//!    page interne « Unknown content type » est reconnue à la fin du
//!    chargement : on revient à la page précédente et on retélécharge.
//!
//! La requête est refaite avec les cookies du site (gestionnaire de données
//! de Servo) et la page d'origine en `Referer`. Un fichier issu d'un
//! formulaire (POST) ne peut pas être redemandé : message clair, pas
//! d'essai.
//!
//! Si le serveur répond au retéléchargement par une page HTML (page « votre
//! téléchargement va commencer »), elle est ouverte dans la WebView
//! fantôme (ghost.rs), qui trouve le vrai fichier. Les liens `<a download>`
//! et les fichiers fabriqués par la page (`blob:`, `data:`) arrivent par
//! page_files.rs.
//!
//! En mode secours, WebView2 télécharge lui-même (voir crates/webview) ;
//! seule la fenêtre de fin passe par ici.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

use servo::{CookieSource, Servo};
use url::Url;
use veloquin_download::{Downloader, Failure, Notice, Outcome, Request};
use veloquin_ui::VeloquinUi;

/// Script qui reconnaît la page interne de Servo pour un type qu'il ne sait
/// pas afficher. Renvoie le type MIME, ou une chaîne vide.
pub const UNKNOWN_CONTENT_PROBE: &str = r#"(() => {
  const body = document.body;
  if (!body || document.title || body.children.length !== 1) return "";
  const match = /^Unknown content type \((.*)\)\.$/.exec(body.textContent.trim());
  return match ? match[1] : "";
})()"#;

/// Un même fichier n'est pas relancé pendant ce délai. Certaines pages
/// lancent le téléchargement toutes seules à leur chargement (page « merci »
/// de Firefox) : sans ce garde-fou, le retour arrière les rechargerait et
/// relancerait le fichier sans fin.
const SAME_FILE_DELAY: Duration = Duration::from_secs(60);

/// Ce qui est affiché sous la rangée.
enum Shown {
    Ended(Outcome),
}

pub struct Downloads {
    downloader: Downloader,
    shown: RefCell<Option<Shown>>,
    waiting: RefCell<VecDeque<Outcome>>,
    /// Dernière requête de la page (adresse, méthode), pour savoir si un
    /// fichier repéré après coup vient d'un formulaire.
    last_navigation: RefCell<Option<(Url, String)>>,
    /// Téléchargements faits par la WebView du système (taille inconnue
    /// ici : le cube tourne) et nom du dernier.
    webview_active: Cell<usize>,
    webview_name: RefCell<String>,
    /// Adresses reconnues comme des fichiers pendant la session (adresse
    /// demandée par la page et adresse finale), avec l'heure du dernier
    /// départ. Une nouvelle navigation vers l'une d'elles est coupée tout de
    /// suite (204), sans repasser par la page interne de Servo.
    known: RefCell<HashMap<Url, Instant>>,
}

impl Downloads {
    pub fn new(user_agent: &str, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            downloader: Downloader::new(user_agent, wake),
            shown: RefCell::new(None),
            waiting: RefCell::new(VecDeque::new()),
            last_navigation: RefCell::new(None),
            webview_active: Cell::new(0),
            webview_name: RefCell::new(String::new()),
            known: RefCell::new(HashMap::new()),
        }
    }

    /// Note chaque requête de la page (hors redirection).
    pub fn navigation(&self, url: &Url, method: &str) {
        *self.last_navigation.borrow_mut() = Some((url.clone(), method.to_owned()));
    }

    /// Cette adresse a-t-elle déjà donné un fichier pendant la session ?
    pub fn is_known(&self, url: &Url) -> bool {
        self.known.borrow().contains_key(url)
    }

    /// Note le départ de `urls` ; `false` si l'une d'elles est déjà partie
    /// il y a moins d'une minute (rien à relancer).
    fn mark_started(&self, urls: &[&Url]) -> bool {
        let mut known = self.known.borrow_mut();
        let recent = urls.iter().any(|url| {
            known
                .get(*url)
                .is_some_and(|at| at.elapsed() < SAME_FILE_DELAY)
        });
        if !recent {
            let now = Instant::now();
            for url in urls {
                known.insert((*url).clone(), now);
            }
        }
        !recent
    }

    /// Lien vers un fichier coupé à la requête : téléchargement, sauf si le
    /// même vient de partir.
    pub fn start_link(&self, servo: &Servo, url: Url, referrer: Option<Url>) {
        if self.mark_started(&[&url]) {
            self.start_from_servo(servo, url, referrer, None, true);
        } else {
            log::info!("{url} vient déjà d'être téléchargé : pas de doublon");
        }
    }

    /// Lien `<a download>` de la page : la page demande ce fichier tel
    /// quel, sous le nom proposé. Pas de garde-fou contre les doublons :
    /// c'est un clic voulu, pas une navigation qui boucle.
    pub fn start_page_link(&self, servo: &Servo, url: Url, name: String, referrer: Option<Url>) {
        log::info!("lien de téléchargement de la page : {url}");
        let name = (!name.trim().is_empty()).then_some(name);
        self.start_from_servo(servo, url, referrer, name, false);
    }

    /// Fichier trouvé par la WebView fantôme : enregistré tel quel.
    pub fn start_found(&self, servo: &Servo, url: Url, referrer: Option<Url>) {
        self.mark_started(&[&url]);
        self.start_from_servo(servo, url, referrer, None, false);
    }

    /// Fichier fabriqué par la page (`blob:`, `data:`), reçu en entier.
    pub fn save_page_file(&self, name: &str, content_type: &str, bytes: Vec<u8>) {
        let content_type = (!content_type.is_empty()).then_some(content_type);
        self.downloader.save_bytes(name, content_type, bytes);
    }

    /// Fichier de la page illisible ou trop gros, ou page de
    /// téléchargement sans fichier : message d'échec.
    pub fn report_no_file(&self, name: String) {
        let name = if name.trim().is_empty() {
            "download".to_owned()
        } else {
            veloquin_download::sanitize(&name)
        };
        self.downloader.report(Outcome::Failed {
            name,
            reason: Failure::NoFile,
        });
    }

    /// La WebView fantôme n'a rien trouvé à temps.
    pub fn ghost_timed_out(&self, request: &Request) {
        let name = request
            .name
            .clone()
            .unwrap_or_else(|| veloquin_download::file_name(None, &request.url, None));
        self.report_no_file(name);
    }

    /// Retélécharge `url` avec les cookies que Servo enverrait.
    fn start_from_servo(
        &self,
        servo: &Servo,
        url: Url,
        referrer: Option<Url>,
        name: Option<String>,
        follow_pages: bool,
    ) {
        let cookies = servo
            .site_data_manager()
            .cookies_for_url(url.clone(), CookieSource::HTTP)
            .iter()
            .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
            .collect::<Vec<_>>();
        let cookies = (!cookies.is_empty()).then(|| cookies.join("; "));
        self.downloader.start(Request {
            url,
            cookies,
            referrer: referrer.filter(|referrer| matches!(referrer.scheme(), "http" | "https")),
            name,
            follow_pages,
        });
    }

    /// Fichier repéré après coup sur la page interne de Servo : formulaire
    /// (rien à faire) ou retéléchargement.
    /// `url` est l'adresse finale (après redirections) ; la dernière
    /// requête de la page donne l'adresse demandée et la méthode. Renvoie
    /// `false` si ce fichier vient déjà de partir : la page qui l'a lancé
    /// le relance en boucle, il ne faut pas y revenir.
    pub fn start_after_servo_page(&self, servo: &Servo, url: Url, referrer: Option<Url>) -> bool {
        let (requested, method) = self
            .last_navigation
            .borrow()
            .clone()
            .unwrap_or_else(|| (url.clone(), "GET".to_owned()));
        if method != "GET" {
            self.downloader.report(Outcome::Failed {
                name: veloquin_download::file_name(None, &url, None),
                reason: Failure::Form,
            });
            return true;
        }
        if self.mark_started(&[&requested, &url]) {
            self.start_from_servo(servo, url, referrer, None, true);
            true
        } else {
            log::info!("{url} vient déjà d'être téléchargé : pas de doublon");
            false
        }
    }

    /// Fin d'un téléchargement fait par la WebView du système.
    pub fn report(&self, outcome: Outcome) {
        self.webview_active
            .set(self.webview_active.get().saturating_sub(1));
        self.downloader.report(outcome);
    }

    /// Un téléchargement commence (WebView du système).
    pub fn report_started(&self, ui: &VeloquinUi, name: String) {
        self.webview_active.set(self.webview_active.get() + 1);
        *self.webview_name.borrow_mut() = name;
        self.update_cube(ui);
    }

    /// La WebView du système est fermée : ses téléchargements sont annulés.
    pub fn webview_closed(&self, ui: &VeloquinUi) {
        self.webview_active.set(0);
        self.update_cube(ui);
    }

    /// Met le cube de la rangée à jour.
    fn update_cube(&self, ui: &VeloquinUi) {
        let progress = self.downloader.progress().unwrap_or_default();
        let webview = self.webview_active.get();
        let count = progress.count + webview;
        let name = if progress.count > 0 {
            progress.name
        } else {
            self.webview_name.borrow().clone()
        };
        let percent = match progress.total {
            Some(total) if total > 0 && webview == 0 => {
                (progress.received.saturating_mul(100) / total).min(100) as i32
            }
            _ => -1,
        };
        ui.set_download_count(count as i32);
        ui.set_download_name(name.into());
        ui.set_download_percent(percent);
    }

    /// Relit les notices des fils de téléchargement. Renvoie si
    /// l'affichage a changé, et les pages de téléchargement à ouvrir dans
    /// la WebView fantôme.
    pub fn poll(&self, ui: &VeloquinUi) -> (bool, Vec<Request>) {
        let before = (ui.get_download_count(), ui.get_download_percent());
        self.update_cube(ui);
        let notices = self.downloader.take_notices();
        let changed =
            !notices.is_empty() || before != (ui.get_download_count(), ui.get_download_percent());
        let mut pages = Vec::new();
        for notice in notices {
            match notice {
                Notice::Page(request) => pages.push(request),
                notice => self.handle(ui, notice),
            }
        }
        (changed, pages)
    }

    fn handle(&self, ui: &VeloquinUi, notice: Notice) {
        let busy = matches!(*self.shown.borrow(), Some(Shown::Ended(_)));
        match notice {
            // Le départ se voit sur le cube de la rangée ; les pages sont
            // relevées par `poll`.
            Notice::Started(_) | Notice::Page(_) => {}
            Notice::Ended(outcome) if busy => self.waiting.borrow_mut().push_back(outcome),
            Notice::Ended(outcome) => self.show(ui, outcome),
        }
    }

    fn show(&self, ui: &VeloquinUi, outcome: Outcome) {
        match &outcome {
            Outcome::Finished { name, .. } => {
                ui.set_notice_name(name.as_str().into());
                ui.set_notice_kind(2);
            }
            Outcome::Failed { name, reason } => {
                ui.set_notice_name(name.as_str().into());
                ui.set_notice_reason(reason_code(reason));
                ui.set_notice_kind(3);
            }
        }
        *self.shown.borrow_mut() = Some(Shown::Ended(outcome));
    }

    /// OK : ouvre le dossier si le fichier est arrivé, puis passe au suivant.
    pub fn ok(&self, ui: &VeloquinUi) {
        if let Some(Shown::Ended(Outcome::Finished { path, .. })) = &*self.shown.borrow() {
            show_in_folder(path);
        }
        self.dismiss(ui);
    }

    /// Clic sur le cube : ouvre le dossier Téléchargements.
    pub fn open_folder(&self) {
        if let Some(dir) = veloquin_download::download_dir() {
            open_dir(&dir);
        }
    }

    pub fn dismiss(&self, ui: &VeloquinUi) {
        self.shown.borrow_mut().take();
        match self.waiting.borrow_mut().pop_front() {
            Some(next) => self.show(ui, next),
            None => ui.set_notice_kind(0),
        }
    }

    /// Fermeture : arrête tout et efface les fichiers inachevés.
    pub fn shutdown(&self) {
        self.downloader.shutdown(std::time::Duration::from_secs(2));
    }
}

/// Cause affichée (voir `notice-reason` dans veloquin.slint).
fn reason_code(reason: &Failure) -> i32 {
    match reason {
        Failure::Refused(_) => 1,
        Failure::Network => 2,
        Failure::Disk(_) => 3,
        Failure::Form => 4,
        Failure::Http(_) => 5,
        Failure::NoFolder => 6,
        Failure::NoFile => 7,
    }
}

fn open_dir(dir: &Path) {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    if let Err(error) = std::process::Command::new(program).arg(dir).spawn() {
        log::warn!("ouverture du dossier impossible : {error}");
    }
}

/// Ouvre le dossier du fichier, fichier sélectionné quand le système le
/// permet.
fn show_in_folder(path: &Path) {
    #[cfg(windows)]
    let spawned = {
        use std::os::windows::process::CommandExt;
        // L'Explorateur attend « /select,"chemin" » d'un seul tenant :
        // l'échappement automatique de Rust le casserait.
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
    };
    #[cfg(not(windows))]
    let spawned = std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path))
        .spawn();
    if let Err(error) = spawned {
        log::warn!("ouverture du dossier impossible : {error}");
    }
}
