/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! WebView fantôme : un `WebView` Servo caché, créé à la demande pour une
//! seule tâche, puis détruit (spec, section 4).
//!
//! Sa tâche : trouver le fichier derrière une page de téléchargement. Quand
//! Veloquin retélécharge un fichier et que le serveur répond par une page
//! HTML (« votre téléchargement va commencer », redirection en JavaScript
//! ou par `<meta refresh>`, cookies posés par un script), cette page est
//! ouverte ici, hors de la vue de l'utilisateur. Son JavaScript s'exécute ;
//! la première navigation vers un fichier est coupée (204) et le fichier
//! part dans `veloquin-download`, avec les cookies que la page vient de
//! poser. Servo n'a qu'un magasin de cookies, en RAM : rien n'est écrit sur
//! le disque.
//!
//! Règles (spec 4.3) : un seul fantôme à la fois, les suivants attendent ;
//! 30 s au plus, puis destruction et message « aucun fichier ». Servo 0.8
//! n'a pas de `shutdown()` : le `WebView` est détruit quand sa dernière
//! poignée est lâchée, au tour de boucle suivant (jamais pendant l'appel de
//! son propre délégué). Il ne bloque jamais l'interface : tout passe par
//! des messages à Servo.
//!
//! Écart à la spec : le fantôme n'est pas détruit quand l'utilisateur
//! change de page. Il ne vit que 30 s et ne touche pas l'onglet ; le
//! détruire ferait échouer le téléchargement pour rien.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use servo::{
    CreateNewWebViewRequest, JSValue, LoadStatus, OffscreenRenderingContext, PermissionRequest,
    Servo, UserContentManager, WebResourceLoad, WebResourceResponse, WebView, WebViewBuilder,
    WebViewDelegate,
};
use url::Url;
use veloquin_download::Request;

use crate::downloads::UNKNOWN_CONTENT_PROBE;

/// Durée maximale d'une tâche (spec 4.3).
pub const GHOST_TIMEOUT: Duration = Duration::from_secs(30);

/// Ce que l'application fournit au fantôme.
pub trait GhostHost {
    /// Le fantôme a trouvé le fichier : à retélécharger.
    fn ghost_found(&self, url: Url, referrer: Option<Url>);
    /// Ressource d'une page à bloquer (pubs, pisteurs) ?
    fn ghost_should_block(&self, webview: &WebView, request: &servo::WebResourceRequest) -> bool;
}

/// Issue d'une tâche, relevée à chaque tour de boucle.
#[derive(Debug)]
pub enum GhostEnd {
    /// Rien trouvé à temps : la requête d'origine, pour le message.
    TimedOut(Request),
}

struct Task {
    webview: WebView,
    request: Request,
    deadline: Instant,
}

pub struct Ghost {
    task: RefCell<Option<Task>>,
    /// Pages en attente : un seul fantôme à la fois.
    queue: RefCell<VecDeque<Request>>,
    /// Le fantôme a fini (fichier trouvé, plantage) : le lâcher au
    /// prochain tour.
    finished: Rc<Cell<bool>>,
}

impl Ghost {
    pub fn new() -> Self {
        Self {
            task: RefCell::new(None),
            queue: RefCell::new(VecDeque::new()),
            finished: Rc::new(Cell::new(false)),
        }
    }

    /// Ouvre `request` dans un fantôme, ou la met en attente.
    pub fn open(
        &self,
        servo: &Servo,
        context: &Rc<OffscreenRenderingContext>,
        user_content: &Rc<UserContentManager>,
        host: Weak<dyn GhostHost>,
        request: Request,
    ) {
        if self.task.borrow().is_some() {
            self.queue.borrow_mut().push_back(request);
            return;
        }
        log::info!("WebView fantôme : {}", request.url);
        self.finished.set(false);
        let delegate = Rc::new(GhostDelegate {
            host,
            start: request.url.clone(),
            referrer: request.referrer.clone(),
            first_passed: Cell::new(false),
            finished: self.finished.clone(),
        });
        // Même contexte de rendu que la page, comme l'auxiliaire des
        // nouvelles fenêtres : pas de seconde instance WebRender pour un
        // `WebView` jamais affiché.
        // Adresse donnée au constructeur : un `load_request` juste après la
        // création est perdu par Servo 0.8 (le `WebView` charge encore
        // about:blank). Pas de `Referer` du coup : la plupart des pages de
        // téléchargement s'en passent, les cookies suffisent.
        let webview = WebViewBuilder::new(servo, context.clone())
            .url(request.url.clone())
            .delegate(delegate)
            .user_content_manager(user_content.clone())
            .build();
        webview.hide();
        *self.task.borrow_mut() = Some(Task {
            webview,
            request,
            deadline: Instant::now() + GHOST_TIMEOUT,
        });
    }

    /// À chaque tour : lâche le fantôme fini ou trop lent. Renvoie la
    /// prochaine page en attente à ouvrir, et l'échec éventuel.
    pub fn poll(&self) -> (Option<Request>, Option<GhostEnd>) {
        let mut end = None;
        let over = match &*self.task.borrow() {
            Some(_) if self.finished.get() => true,
            Some(task) if Instant::now() >= task.deadline => {
                log::warn!(
                    "WebView fantôme : aucun fichier après 30 s ({})",
                    task.request.url
                );
                end = Some(GhostEnd::TimedOut(task.request.clone()));
                true
            }
            _ => false,
        };
        if over {
            // Dernière poignée lâchée : Servo détruit le `WebView`.
            self.task.borrow_mut().take();
            self.finished.set(false);
        }
        let next = if self.task.borrow().is_none() {
            self.queue.borrow_mut().pop_front()
        } else {
            None
        };
        (next, end)
    }

    /// Prochain réveil nécessaire (fin du délai), s'il y a une tâche.
    pub fn deadline(&self) -> Option<Instant> {
        self.task.borrow().as_ref().map(|task| task.deadline)
    }

    /// `webview` est-il le fantôme ?
    pub fn is(&self, webview: &WebView) -> bool {
        self.task
            .borrow()
            .as_ref()
            .is_some_and(|task| &task.webview == webview)
    }

    /// Lâche tout (avant d'arrêter Servo).
    pub fn close(&self) {
        self.queue.borrow_mut().clear();
        self.task.borrow_mut().take();
    }
}

/// Délégué du fantôme : laisse passer la page de téléchargement, puis
/// attrape le premier fichier.
struct GhostDelegate {
    host: Weak<dyn GhostHost>,
    start: Url,
    referrer: Option<Url>,
    /// La page de départ est passée (elle seule est chargée telle quelle).
    first_passed: Cell<bool>,
    finished: Rc<Cell<bool>>,
}

impl GhostDelegate {
    fn found(&self, url: Url, referrer: Option<Url>) {
        if self.finished.replace(true) {
            return;
        }
        log::info!("WebView fantôme : fichier trouvé, {url}");
        if let Some(host) = self.host.upgrade() {
            host.ghost_found(url, referrer.or_else(|| self.referrer.clone()));
        }
    }
}

impl WebViewDelegate for GhostDelegate {
    fn load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
        let request = load.request();
        log::debug!(
            "fantôme : requête {} (page : {}, redirection : {})",
            request.url,
            request.is_for_main_frame,
            request.is_redirect
        );
        if self.finished.get() {
            let url = request.url.as_url().clone();
            load.intercept(WebResourceResponse::new(url)).cancel();
            return;
        }
        if !request.is_for_main_frame {
            if let Some(host) = self.host.upgrade()
                && host.ghost_should_block(&webview, request)
            {
                let url = request.url.as_url().clone();
                load.intercept(WebResourceResponse::new(url)).cancel();
            }
            return;
        }
        // Redirections : Servo 0.8 donne l'adresse d'origine, pas la
        // nouvelle (docs/servo-api.md). On les laisse suivre ; le fichier
        // éventuel est repéré à la fin du chargement.
        if request.is_redirect {
            return;
        }
        if !self.first_passed.get() && request.url.as_url() == &self.start {
            self.first_passed.set(true);
            return;
        }
        if request.method.as_str() == "GET"
            && veloquin_download::looks_like_download(request.url.as_url())
        {
            let url = request.url.as_url().clone();
            load.intercept(
                WebResourceResponse::new(url.clone()).status_code(http::StatusCode::NO_CONTENT),
            )
            .finish();
            self.found(url, webview.url());
        }
        // Sinon, une autre page : elle se charge, le script de fin la
        // reconnaîtra si c'est un fichier.
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        log::debug!("fantôme : chargement {status:?}");
        if status != LoadStatus::Complete || self.finished.get() {
            return;
        }
        let host = self.host.clone();
        let finished = self.finished.clone();
        let page = webview.clone();
        let referrer = self.referrer.clone();
        webview.evaluate_javascript(UNKNOWN_CONTENT_PROBE, move |result| {
            let Ok(JSValue::String(mime)) = result else {
                return;
            };
            if mime.is_empty() || finished.replace(true) {
                return;
            }
            let Some(url) = page.url() else {
                return;
            };
            log::info!("WebView fantôme : fichier trouvé ({mime}), {url}");
            if let Some(host) = host.upgrade() {
                host.ghost_found(url, referrer);
            }
        });
    }

    /// Pas de fenêtre dans le fantôme.
    fn request_create_new(&self, _: WebView, _: CreateNewWebViewRequest) {}

    fn request_permission(&self, _: WebView, request: PermissionRequest) {
        request.deny();
    }

    /// Plantage : rien à recharger, le délai de 30 s le détruira et
    /// affichera l'échec.
    fn notify_crashed(&self, _: WebView, reason: String, _: Option<String>) {
        log::warn!("WebView fantôme : plantage du rendu ({reason})");
    }
}
