/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Blocage pub, commun aux deux moteurs (phases P2 et P2b).
//!
//! - Au démarrage, le moteur compilé lors d'un lancement précédent est relu
//!   (quelques millisecondes), puis un thread met les listes à jour si elles
//!   ont plus d'un jour et remet le nouveau moteur au thread principal. Au
//!   tout premier lancement, les pages s'affichent sans blocage le temps du
//!   téléchargement (quelques secondes) : jamais d'attente devant la
//!   fenêtre.
//! - Avec Servo, chaque requête passe par `WebViewDelegate::load_web_resource` :
//!   une requête bloquée reçoit une réponse interceptée puis annulée, la page
//!   la voit échouer comme une erreur réseau. Avec la WebView de secours, par
//!   `WebResourceRequested` (voir `veloquin-webview`), même moteur de filtres.
//! - Filtres cosmétiques : voir `veloquin_adblock::cosmetic`.
//!
//! Le blocage est silencieux : ni compteur, ni menu, ni liste (spec).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use content_security_policy::Destination;
use servo::{EventLoopWaker, WebView};
use url::Url;
use veloquin_adblock::cosmetic::{hide_css, page_script, parse_collected};
use veloquin_adblock::lists::{self, FilterStore};
use veloquin_adblock::{AdBlocker, PageCosmetics, ResourceKind};
use veloquin_core::Engine;

pub struct Blocking {
    engine: RefCell<Option<Rc<AdBlocker>>>,
    updates: Receiver<AdBlocker>,
    /// Filtres cosmétiques de la page en cours de chargement.
    page: RefCell<Option<Rc<PageCosmetics>>>,
    /// Change à chaque nouvelle page : un résultat de script qui arrive
    /// après un changement de page est ignoré.
    generation: Cell<u64>,
    /// Scripts à exécuter au prochain tour : Servo 0.8 panique si l'on
    /// appelle `evaluate_javascript` depuis le rappel d'un autre script.
    /// Chacun garde la page (génération) pour laquelle il a été fait.
    pending_scripts: RefCell<Vec<(u64, String)>>,
    blocked: Cell<u64>,
}

/// `%LOCALAPPDATA%\Veloquin\filters` sous Windows,
/// `~/.local/share/veloquin/filters` sous Linux. Jamais dans le dossier du
/// cache, qui est effacé à chaque fermeture.
fn filters_dir() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "Veloquin"
    } else {
        "veloquin"
    };
    Some(dirs::data_local_dir()?.join(name).join("filters"))
}

impl Blocking {
    /// Relit le moteur enregistré et lance la mise à jour des listes en
    /// arrière-plan. `waker` réveille la boucle quand un moteur est prêt.
    pub fn start(waker: Box<dyn EventLoopWaker>, user_agent: String) -> Self {
        let (sender, updates) = channel();
        let Some(dir) = filters_dir() else {
            log::warn!("pas de dossier pour les listes de filtres : blocage inactif");
            return Self::with(None, updates);
        };
        let store = FilterStore::new(dir);
        let engine = store.load();
        let have_engine = engine.is_some();
        let spawned = std::thread::Builder::new()
            .name("veloquin-filtres".into())
            .spawn(move || {
                let fetch = |url: &str| lists::download(url, &user_agent);
                if let Some(blocker) = store.refresh(have_engine, fetch)
                    && sender.send(blocker).is_ok()
                {
                    waker.wake();
                }
            });
        if let Err(error) = spawned {
            log::warn!("mise à jour des filtres impossible : {error}");
        }
        Self::with(engine, updates)
    }

    fn with(engine: Option<AdBlocker>, updates: Receiver<AdBlocker>) -> Self {
        Self {
            engine: RefCell::new(engine.map(Rc::new)),
            updates,
            page: RefCell::new(None),
            generation: Cell::new(0),
            pending_scripts: RefCell::new(Vec::new()),
            blocked: Cell::new(0),
        }
    }

    /// À appeler à chaque tour de boucle, après celui de Servo : prend le
    /// moteur mis à jour et lance les scripts en attente dans la page
    /// affichée.
    pub fn poll(&self, page: Option<&dyn Engine>) {
        let scripts = std::mem::take(&mut *self.pending_scripts.borrow_mut());
        if let Some(page) = page {
            let generation = self.generation.get();
            for (made_for, script) in scripts {
                // Fait pour une page déjà quittée : jamais injecté ailleurs.
                if made_for == generation {
                    page.run_script(script, Box::new(|_| {}));
                }
            }
        }
        match self.updates.try_recv() {
            Ok(blocker) => {
                log::info!("nouveau moteur de filtres en place");
                *self.engine.borrow_mut() = Some(Rc::new(blocker));
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
        }
    }

    fn engine(&self) -> Option<Rc<AdBlocker>> {
        self.engine.borrow().clone()
    }

    /// Décide du sort d'une requête d'une page Servo.
    pub fn should_block(&self, page: &WebView, request: &servo::WebResourceRequest) -> bool {
        let kind = resource_kind(request.destination, request.is_for_main_frame);
        let source = request
            .referrer_url
            .as_ref()
            .map(|url| url.as_url().clone())
            .or_else(|| page.url());
        self.should_block_url(request.url.as_url(), source.as_ref(), kind)
    }

    /// Décide du sort d'une requête, quel que soit le moteur : `url` est
    /// demandée par la page `source`.
    pub fn should_block_url(&self, url: &Url, source: Option<&Url>, kind: ResourceKind) -> bool {
        let Some(engine) = self.engine() else {
            return false;
        };
        let block = engine.should_block(url, source, kind);
        if block {
            let count = self.blocked.get() + 1;
            self.blocked.set(count);
            log::debug!("bloqué ({count}) : {url}");
        }
        block
    }

    /// Une nouvelle page commence : on oublie les filtres de la précédente.
    pub fn page_started(&self) {
        self.generation.set(self.generation.get() + 1);
        self.page.borrow_mut().take();
    }

    /// Le `<head>` est lu (ou la page a fini de charger) : injecte les
    /// filtres cosmétiques, puis les règles génériques qui visent les classes
    /// et identifiants présents dans la page.
    pub fn inject_cosmetics(self: &Rc<Self>, page: &dyn Engine) {
        let Some(engine) = self.engine() else {
            return;
        };
        let Some(url) = page.url() else {
            return;
        };
        let (cosmetics, css) = {
            let mut page = self.page.borrow_mut();
            match page.as_ref() {
                // Déjà fait pour cette page : seulement les classes nouvelles.
                Some(cosmetics) => (cosmetics.clone(), String::new()),
                None => {
                    let cosmetics = Rc::new(engine.page_cosmetics(&url));
                    *page = Some(cosmetics.clone());
                    (cosmetics.clone(), hide_css(&cosmetics.hide_selectors))
                }
            }
        };
        if css.is_empty() && !cosmetics.generic_allowed {
            return;
        }
        let script = page_script(&css, cosmetics.generic_allowed);
        let generation = self.generation.get();
        let this = Rc::downgrade(self);
        page.run_script(
            script,
            Box::new(move |collected| {
                let Some(this) = this.upgrade() else { return };
                if this.generation.get() != generation {
                    return;
                }
                let Some(collected) = collected else { return };
                let (classes, ids) = parse_collected(&collected);
                if classes.is_empty() && ids.is_empty() {
                    return;
                }
                let selectors = engine.generic_selectors(&classes, &ids, &cosmetics);
                log::debug!(
                    "cosmétique {url} : {} propres au site, {} génériques",
                    cosmetics.hide_selectors.len(),
                    selectors.len()
                );
                if !selectors.is_empty() {
                    let script = page_script(&hide_css(&selectors), false);
                    this.pending_scripts.borrow_mut().push((generation, script));
                }
            }),
        );
    }
}

/// Type d'une requête Servo, d'après sa `Destination` Fetch.
///
/// Servo 0.8 ne réexporte pas ce type : il vient de la crate
/// `content-security-policy` (même version que Servo, voir Cargo.toml).
/// Le `match` est exhaustif, sans cas par défaut : si une montée de Servo
/// change de version de cette crate (type différent) ou ajoute une
/// destination, la compilation échoue au lieu de classer la requête au
/// hasard.
pub fn resource_kind(destination: Destination, is_main_frame: bool) -> ResourceKind {
    match destination {
        Destination::Document if is_main_frame => ResourceKind::MainFrame,
        Destination::Document | Destination::Frame | Destination::IFrame => ResourceKind::SubFrame,
        Destination::Script
        | Destination::Worker
        | Destination::SharedWorker
        | Destination::ServiceWorker
        | Destination::AudioWorklet
        | Destination::PaintWorklet
        | Destination::Xslt => ResourceKind::Script,
        Destination::Style => ResourceKind::Stylesheet,
        Destination::Image => ResourceKind::Image,
        Destination::Font => ResourceKind::Font,
        Destination::Audio | Destination::Video | Destination::Track => ResourceKind::Media,
        Destination::Object | Destination::Embed => ResourceKind::Object,
        // `fetch()` et XHR n'ont pas de destination.
        Destination::None | Destination::Json | Destination::Text => ResourceKind::XmlHttpRequest,
        Destination::Report => ResourceKind::Ping,
        Destination::Manifest | Destination::WebIdentity => ResourceKind::Other,
    }
}

/// Adresse sans paramètres de pistage (barre, liens, redirections).
pub fn clean(url: Url) -> Url {
    match veloquin_adblock::clean_url(&url) {
        Some(cleaned) => {
            log::debug!("paramètres de pistage retirés : {url} → {cleaned}");
            cleaned
        }
        None => url,
    }
}

/// Réponse de remplacement pour une page dont l'adresse porte des
/// paramètres de pistage : une page vide qui part aussitôt vers l'adresse
/// nettoyée. `location.replace` ne laisse pas d'entrée dans l'historique :
/// Précédent ne retombe pas dessus.
pub fn redirect_response(url: Url) -> servo::WebResourceResponse {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static("no-store"),
    );
    servo::WebResourceResponse::new(url).headers(headers)
}

pub fn redirect_body(cleaned: &Url) -> Vec<u8> {
    veloquin_core::redirect_page(cleaned).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_de_requete() {
        assert_eq!(
            resource_kind(Destination::Document, true),
            ResourceKind::MainFrame
        );
        assert_eq!(
            resource_kind(Destination::Document, false),
            ResourceKind::SubFrame
        );
        assert_eq!(
            resource_kind(Destination::IFrame, false),
            ResourceKind::SubFrame
        );
        assert_eq!(
            resource_kind(Destination::None, false),
            ResourceKind::XmlHttpRequest
        );
        assert_eq!(
            resource_kind(Destination::Style, false),
            ResourceKind::Stylesheet
        );
        assert_eq!(
            resource_kind(Destination::Worker, false),
            ResourceKind::Script
        );
        assert_eq!(
            resource_kind(Destination::Report, false),
            ResourceKind::Ping
        );
    }
}
