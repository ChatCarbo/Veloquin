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
//! En mode secours, WebView2 télécharge lui-même (voir crates/webview) ;
//! seule la fenêtre de fin passe par ici.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;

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

/// Ce qui est affiché sous la rangée.
enum Shown {
    Started,
    Ended(Outcome),
}

pub struct Downloads {
    downloader: Downloader,
    shown: RefCell<Option<Shown>>,
    waiting: RefCell<VecDeque<Outcome>>,
    /// Dernière requête de la page (adresse, méthode), pour savoir si un
    /// fichier repéré après coup vient d'un formulaire.
    last_navigation: RefCell<Option<(Url, String)>>,
}

impl Downloads {
    pub fn new(user_agent: &str, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            downloader: Downloader::new(user_agent, wake),
            shown: RefCell::new(None),
            waiting: RefCell::new(VecDeque::new()),
            last_navigation: RefCell::new(None),
        }
    }

    /// Note chaque requête de la page (hors redirection).
    pub fn navigation(&self, url: &Url, method: &str) {
        *self.last_navigation.borrow_mut() = Some((url.clone(), method.to_owned()));
    }

    /// Retélécharge `url` avec les cookies que Servo enverrait.
    pub fn start_from_servo(&self, servo: &Servo, url: Url, referrer: Option<Url>) {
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
        });
    }

    /// Fichier repéré après coup sur la page interne de Servo : formulaire
    /// (rien à faire) ou retéléchargement.
    pub fn start_after_servo_page(&self, servo: &Servo, url: Url, referrer: Option<Url>) {
        let from_form = self
            .last_navigation
            .borrow()
            .as_ref()
            .is_some_and(|(last, method)| *last == url && method != "GET");
        if from_form {
            self.downloader.report(Outcome::Failed {
                name: veloquin_download::file_name(None, &url, None),
                reason: Failure::Form,
            });
            return;
        }
        self.start_from_servo(servo, url, referrer);
    }

    /// Fin d'un téléchargement fait par la WebView du système.
    pub fn report(&self, outcome: Outcome) {
        self.downloader.report(outcome);
    }

    /// Un téléchargement commence (WebView du système).
    pub fn report_started(&self, ui: &VeloquinUi, name: String) {
        self.handle(ui, Notice::Started(veloquin_download::Started { name }));
    }

    /// Relit les notices des fils de téléchargement. `true` si l'affichage
    /// a changé.
    pub fn poll(&self, ui: &VeloquinUi) -> bool {
        let notices = self.downloader.take_notices();
        let changed = !notices.is_empty();
        for notice in notices {
            self.handle(ui, notice);
        }
        changed
    }

    fn handle(&self, ui: &VeloquinUi, notice: Notice) {
        let busy = matches!(*self.shown.borrow(), Some(Shown::Ended(_)));
        match notice {
            Notice::Started(started) => {
                if !busy {
                    ui.set_notice_name(started.name.into());
                    ui.set_notice_kind(1);
                    *self.shown.borrow_mut() = Some(Shown::Started);
                }
            }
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
