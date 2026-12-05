/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Mono-onglet : un seul `WebView` visible.
//!
//! `window.open()` et `target="_blank"` passent par
//! `WebViewDelegate::request_create_new`, qui ne donne pas l'URL (voir
//! docs/servo-api.md). Contournement : on crée un `WebView` auxiliaire
//! invisible, minuscule, dont le délégué (`PopupCatcher`) refuse la
//! première vraie navigation, en garde l'URL et la charge dans l'onglet
//! unique. L'auxiliaire est ensuite lâché, ce qui le détruit.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use servo::{
    CreateNewWebViewRequest, NavigationRequest, OffscreenRenderingContext, WebView,
    WebViewDelegate, WindowRenderingContext,
};
use url::Url;
use winit::dpi::PhysicalSize;

/// Ce que l'onglet unique doit faire d'une URL attrapée.
pub trait OpenInPage {
    fn open_in_page(&self, url: Url);
}

#[derive(Default)]
pub struct TabManager {
    /// L'onglet unique, visible.
    page: RefCell<Option<WebView>>,
    /// `WebView` auxiliaire en attente de sa première navigation.
    popup: RefCell<Option<WebView>>,
    /// L'auxiliaire a rendu son URL : le lâcher au prochain tour.
    popup_done: Cell<bool>,
    /// Contexte de rendu 1 × 1 des auxiliaires, créé au premier besoin.
    popup_context: RefCell<Option<Rc<OffscreenRenderingContext>>>,
}

impl TabManager {
    pub fn page(&self) -> Option<WebView> {
        self.page.borrow().clone()
    }

    pub fn set_page(&self, webview: WebView) {
        *self.page.borrow_mut() = Some(webview);
    }

    /// Une page demande une nouvelle fenêtre : on l'attrape.
    pub fn catch_popup(
        &self,
        request: CreateNewWebViewRequest,
        window_context: &Rc<WindowRenderingContext>,
        target: Weak<dyn OpenInPage>,
    ) {
        let context = self
            .popup_context
            .borrow_mut()
            .get_or_insert_with(|| {
                Rc::new(window_context.offscreen_context(PhysicalSize::new(1, 1)))
            })
            .clone();
        let webview = request
            .builder(context)
            .delegate(Rc::new(PopupCatcher { target }))
            .build();
        webview.hide();
        // Un seul auxiliaire à la fois : le précédent est lâché.
        *self.popup.borrow_mut() = Some(webview);
        self.popup_done.set(false);
    }

    /// L'auxiliaire a rendu son URL : il sera lâché au prochain tour (pas
    /// pendant l'appel de son propre délégué).
    pub fn popup_redirected(&self) {
        self.popup_done.set(true);
    }

    /// À appeler après chaque tour de la boucle de Servo.
    pub fn collect_popup(&self) {
        if self.popup_done.replace(false) {
            self.popup.borrow_mut().take();
        }
    }

    /// Lâche tous les `WebView` (avant d'arrêter Servo).
    pub fn close_all(&self) {
        self.popup.borrow_mut().take();
        self.page.borrow_mut().take();
        self.popup_context.borrow_mut().take();
    }
}

/// Délégué du `WebView` auxiliaire.
struct PopupCatcher {
    target: Weak<dyn OpenInPage>,
}

impl WebViewDelegate for PopupCatcher {
    fn request_navigation(&self, _: WebView, request: NavigationRequest) {
        let url = request.url.clone();
        if url.as_str() == "about:blank" {
            request.allow();
            return;
        }
        request.deny();
        if let Some(target) = self.target.upgrade() {
            log::info!("nouvelle fenêtre redirigée dans l'onglet unique : {url}");
            target.open_in_page(url);
        }
    }

    /// Pas de fenêtre dans la fenêtre : un auxiliaire n'en ouvre pas d'autre.
    fn request_create_new(&self, _: WebView, _: CreateNewWebViewRequest) {}
}
