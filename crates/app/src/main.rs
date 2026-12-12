/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Veloquin, phase P2b : fenêtre arrondie sans barre de titre, rangée Slint
//! claire (logo avec la version en infobulle, Précédent, Suivant, Recharger,
//! barre unique avec loupe et étoile, icône « moteur »), un onglet unique, les
//! favoris, le blocage des pubs et des pisteurs (EasyList, EasyPrivacy,
//! nettoyage des liens), et deux moteurs : Servo par défaut, la WebView du
//! système (WebView2) en secours, au choix de l'utilisateur.
//!
//! Usage : `veloquin [adresse ou recherche]`. Sans argument, ouvre
//! DuckDuckGo.
//!
//! Raccourcis : Ctrl+L, Alt+D ou F6 barre d'adresse ; Alt+← précédent ;
//! Alt+→ suivant ; F5 ou Ctrl+R recharger ; Ctrl+D étoile ; Ctrl+= ou Ctrl++
//! (ou Ctrl+molette) agrandir, Ctrl+− réduire, Ctrl+0 taille normale.

// Pas de console noire derrière la fenêtre en release sous Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod blocking;
mod cache;
mod compose;
mod downloads;
mod engine;
mod ghost;
mod keys;
mod page_files;
mod popup;
mod tabs;

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use euclid::Scale;
use servo::{
    ConsoleLogLevel, CreateNewWebViewRequest, Cursor, EventLoopWaker, LoadStatus,
    OffscreenRenderingContext, Opts, PermissionRequest, Preferences, RenderingContext, Servo,
    ServoBuilder, StorageType, UserContentManager, UserScript, WebResourceLoad,
    WebResourceResponse, WebView, WebViewBuilder, WebViewDelegate, WindowRenderingContext,
};
use url::Url;
use veloquin_core::{Bookmarks, Engine, EngineKind};
use veloquin_platform::{Waker, WakerEvent, cursor, input, window_style};
use veloquin_ui::{ModelRc, SuggestionRow, UiLayer, VecModel, VeloquinUi};
use veloquin_webview::{Bounds, Shortcut, SystemWebView};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{
    ElementState, KeyEvent, MouseButton, MouseScrollDelta, StartCause, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

use crate::blocking::Blocking;
use crate::compose::Compositor;
use crate::downloads::Downloads;
use crate::engine::ServoPage;
use crate::ghost::{Ghost, GhostEnd, GhostHost};
use crate::page_files::{PageFile, PageFiles};
use crate::popup::SuggestionPopup;
use crate::tabs::{OpenInPage, TabManager};

const APP_NAME: &str = "Veloquin";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Largeur de la bordure invisible qui sert à redimensionner la fenêtre
/// sans barre de titre, en pixels physiques.
const RESIZE_BORDER: f64 = 6.0;

/// Pages gardées vivantes en mémoire pour Précédent / Suivant instantanés.
/// Servo en garde 20 par défaut ; au-delà, la page est rechargée. C'est le
/// gain de mémoire le plus simple : chaque page gardée pèse plusieurs
/// dizaines de Mo.
const KEPT_PAGES: i64 = 2;

/// Délai maximal entre deux clics pour un double-clic.
/// Délai pendant lequel un clic ou une touche autorise une nouvelle fenêtre
/// (durée d'« activation transitoire » de Chromium et Firefox).
const USER_GESTURE_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(500);

/// User-Agent propre à Veloquin (spec : aucune imitation d'un autre
/// navigateur). Servo 0.8 annonce par défaut « rv:153.0 … Firefox/153.0 » :
/// on le remplace. « Mozilla/5.0 » reste, c'est le préfixe commun à tous les
/// navigateurs, sans lequel beaucoup de sites refusent de répondre.
fn user_agent() -> String {
    let platform = if cfg!(windows) {
        "Windows NT 10.0; Win64; x64"
    } else if cfg!(target_os = "android") {
        "Android; Mobile"
    } else if cfg!(target_arch = "aarch64") {
        "X11; Linux aarch64"
    } else {
        "X11; Linux x86_64"
    };
    format!("Mozilla/5.0 ({platform}) Servo/0.8.0 Veloquin/{VERSION}")
}

fn main() -> Result<(), Box<dyn Error>> {
    veloquin_platform::crash_dialog::attach_console_for_logs();
    veloquin_platform::crash_dialog::install(APP_NAME, VERSION);

    // Servo utilise rustls : il faut choisir le fournisseur crypto une fois,
    // avant toute connexion.
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|_| "fournisseur crypto rustls déjà installé")?;

    let typed = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let start_url = veloquin_core::resolve(&typed);

    let event_loop = EventLoop::<WakerEvent>::with_user_event().build()?;
    let mut app = App::Initial {
        waker: Waker::new(&event_loop),
        start_url,
        focus_bar: typed.trim().is_empty(),
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

enum App {
    /// Avant le premier `resumed` : pas encore de fenêtre.
    Initial {
        waker: Waker,
        start_url: Url,
        focus_bar: bool,
    },
    Running(Rc<AppState>),
    Exiting,
}

/// État de la fenêtre et du moteur. Sert aussi de délégué du `WebView`.
struct AppState {
    window: Window,
    servo: Servo,
    window_context: Rc<WindowRenderingContext>,
    /// La page est rendue hors écran, puis copiée sous la rangée du haut.
    page_context: Rc<OffscreenRenderingContext>,
    ui: UiLayer,
    compositor: RefCell<Compositor>,
    tabs: TabManager,
    /// Blocage pub et anti-pistage.
    blocking: Rc<Blocking>,
    bookmarks: RefCell<Bookmarks>,
    /// Index des favoris affichés en suggestion, dans l'ordre affiché.
    suggested: RefCell<Vec<usize>>,
    suggestions: Rc<VecModel<SuggestionRow>>,
    page_title: RefCell<String>,
    cursor_position: Cell<PhysicalPosition<f64>>,
    modifiers: Cell<ModifiersState>,
    /// Le pointeur est sur l'interface (et non sur la page).
    pointer_on_ui: Cell<bool>,
    /// Bord de fenêtre sous le pointeur, pour redimensionner.
    resize_edge: Cell<Option<ResizeDirection>>,
    /// Servo a une nouvelle image à peindre.
    page_dirty: Cell<bool>,
    /// Fenêtre réduite ou entièrement couverte : page en veille, plus aucun
    /// dessin ni réveil pour l'interface (phase P4, énergie).
    hidden: Cell<bool>,
    /// Fenêtre entièrement couverte (X11) : compte avec la réduction.
    occluded: Cell<bool>,
    /// Compteurs de la boucle, journalisés en `debug` (diagnostic P4).
    stats: LoopStats,
    exit_requested: Cell<bool>,
    /// Dernier clic sur une zone vide de la rangée, pour le double-clic.
    last_drag_press: Cell<Option<Instant>>,
    /// Adresse tapée sans schéma et complétée en `https://` : repli en
    /// `http://` si elle échoue (voir `veloquin_core::https_was_guessed`).
    https_guess: RefCell<Option<Url>>,
    /// Dernier clic ou touche envoyé à la page : seules les nouvelles fenêtres
    /// qui suivent un geste de l'utilisateur sont ouvertes.
    last_page_gesture: Cell<Option<Instant>>,
    /// Moteur de secours, quand l'utilisateur l'a choisi. `None` = Servo.
    fallback: RefCell<Option<Rc<SystemWebView>>>,
    /// Événements de la WebView de secours, traités au tour suivant, avec
    /// la session de la WebView qui les a envoyés.
    fallback_events: Rc<RefCell<Vec<(u64, veloquin_webview::Event)>>>,
    /// Session de moteur en cours : change à chaque bascule. Un événement
    /// d'une WebView déjà fermée (arrivé en retard) est ignoré.
    engine_session: Cell<u64>,
    /// Réveille la boucle quand la WebView de secours a un événement.
    fallback_waker: Box<dyn EventLoopWaker>,
    /// Suggestions de la barre en mode secours (fenêtre à part).
    popup: RefCell<Option<SuggestionPopup>>,
    /// Clic sur l'icône « moteur » : bascule à la fin du tour.
    switch_requested: Cell<bool>,
    /// Téléchargements et fenêtre de fin.
    downloads: Downloads,
    /// Liens `<a download>` et fichiers fabriqués par la page.
    page_files: PageFiles,
    /// Script de `page_files`, injecté au début de chaque page.
    user_content: Rc<UserContentManager>,
    /// WebView fantôme des pages de téléchargement.
    ghost: Ghost,
    self_weak: RefCell<Weak<AppState>>,
}

impl AppState {
    fn new(event_loop: &ActiveEventLoop, waker: Waker) -> Result<Rc<Self>, Box<dyn Error>> {
        let attributes = Window::default_attributes()
            .with_title(APP_NAME)
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_min_inner_size(LogicalSize::new(480.0, 240.0))
            .with_decorations(false)
            .with_theme(Some(winit::window::Theme::Light));
        let attributes = window_style::with_app_icon(attributes);
        let window = event_loop.create_window(attributes)?;
        window_style::round_corners(&window);

        let display_handle = event_loop.display_handle()?;
        let window_handle = window.window_handle()?;
        let window_context = Rc::new(
            WindowRenderingContext::new(display_handle, window_handle, window.inner_size())
                .map_err(|error| format!("contexte de rendu OpenGL impossible : {error:?}"))?,
        );
        window_context
            .make_current()
            .map_err(|error| format!("make_current a échoué : {error:?}"))?;

        // L'interface d'abord : elle donne la hauteur de la rangée du haut.
        let language = veloquin_ui::language_for(sys_locale::get_locale().as_deref());
        let ui = UiLayer::new(language).map_err(|error| format!("interface Slint : {error}"))?;
        ui.set_scale_factor(window.scale_factor() as f32);
        let size = window.inner_size();
        let page_context = Rc::new(window_context.offscreen_context(page_size(size, &ui)));

        // Aucun dossier de configuration : cookies, HSTS et cache
        // d'authentification restent en RAM. Seul le cache HTTP va sur disque,
        // dans un dossier à nous effacé au démarrage et à la fermeture (voir
        // cache.rs). `temporary_storage` doit rester à false : avec un chemin
        // explicite, Servo 0.8.0 désactiverait le cache. Détails dans
        // docs/servo-api.md.
        let opts = Opts {
            config_dir: None,
            temporary_storage: false,
            ..Opts::default()
        };
        let preferences = Preferences {
            session_history_max_length: KEPT_PAGES,
            user_agent: user_agent(),
            network_http_disk_cache: cache::prepare(),
            network_http_disk_cache_size: cache::MAX_SIZE,
            // WebRTC peut révéler l'adresse IP locale (STUN). Déjà coupé par
            // défaut dans Servo 0.8 : on le verrouille pour qu'une montée de
            // version ne l'active pas en silence.
            dom_webrtc_enabled: false,
            dom_webrtc_transceiver_enabled: false,
            // IndexedDB écrirait ses bases sur disque même sans dossier de
            // profil (dossiers créés par servo-storage). Coupé par défaut
            // dans Servo 0.8 : verrouillé, comme les service workers, qui
            // survivent à la page.
            dom_indexeddb_enabled: false,
            dom_serviceworker_enabled: false,
            // Accept-Language suit la langue de l'interface, une seule
            // langue sans région (« fr » ou « en ») : moins distinctif que
            // la locale complète du système.
            intl_locale_override: language.to_owned(),
            ..Preferences::default()
        };
        // Redirections HTTP : paramètres de pistage retirés de l'adresse
        // suivie (filtre ajouté à la copie de servo-net, vendor/README.md).
        net::veloquin::set_redirect_filter(veloquin_adblock::clean_url);
        let filters_waker = waker.clone_box();
        let fallback_waker = waker.clone_box();
        let downloads_waker = waker.clone_box();
        let servo = ServoBuilder::default()
            .opts(opts)
            .preferences(preferences)
            .event_loop_waker(Box::new(waker))
            .build();
        // Installe le logger global (env_logger, lu dans RUST_LOG) : ne pas
        // en installer un autre avant, sinon Servo panique.
        servo.setup_logging();

        // Relit le moteur de filtres enregistré (quelques millisecondes) et
        // lance la mise à jour des listes en arrière-plan.
        let blocking = Rc::new(Blocking::start(filters_waker, user_agent()));

        // Script des liens `<a download>` et des fichiers `blob:`/`data:`,
        // injecté au début de chaque page (page_files.rs).
        let page_files = PageFiles::new();
        let user_content = Rc::new(UserContentManager::new(&servo));
        user_content.add_script(Rc::new(UserScript::new(
            page_files.script().to_owned(),
            None,
        )));

        let bookmarks = load_bookmarks();
        let suggestions = Rc::new(VecModel::default());
        ui.ui.set_suggestions(ModelRc::from(suggestions.clone()));
        ui.ui.set_version(VERSION.into());
        // Le dossier de la WebView de secours est effacé au démarrage aussi
        // (plantage précédent). L'icône « moteur » n'apparaît que si la
        // WebView du système est là.
        veloquin_webview::wipe_data(Duration::from_secs(1));
        ui.ui
            .set_engine_switch_available(SystemWebView::is_available());

        let state = Rc::new(Self {
            window,
            servo,
            window_context,
            page_context,
            ui,
            compositor: RefCell::new(Compositor::new()),
            tabs: TabManager::default(),
            blocking,
            bookmarks: RefCell::new(bookmarks),
            suggested: RefCell::new(Vec::new()),
            suggestions,
            page_title: RefCell::new(String::new()),
            cursor_position: Cell::new(PhysicalPosition::new(0.0, 0.0)),
            modifiers: Cell::new(ModifiersState::empty()),
            pointer_on_ui: Cell::new(false),
            resize_edge: Cell::new(None),
            page_dirty: Cell::new(false),
            hidden: Cell::new(false),
            occluded: Cell::new(false),
            stats: LoopStats::default(),
            exit_requested: Cell::new(false),
            last_drag_press: Cell::new(None),
            https_guess: RefCell::new(None),
            last_page_gesture: Cell::new(None),
            fallback: RefCell::new(None),
            fallback_events: Rc::new(RefCell::new(Vec::new())),
            engine_session: Cell::new(0),
            fallback_waker,
            popup: RefCell::new(None),
            switch_requested: Cell::new(false),
            downloads: Downloads::new(&user_agent(), move || downloads_waker.wake()),
            page_files,
            user_content,
            ghost: Ghost::new(),
            self_weak: RefCell::new(Weak::new()),
        });
        *state.self_weak.borrow_mut() = Rc::downgrade(&state);
        state.connect_ui();
        Ok(state)
    }

    /// Branche les rappels de l'interface Slint.
    fn connect_ui(self: &Rc<Self>) {
        let ui = &self.ui.ui;
        let weak = Rc::downgrade(self);
        let with = move |f: fn(&AppState)| {
            let weak = weak.clone();
            move || {
                if let Some(state) = weak.upgrade() {
                    f(&state);
                }
            }
        };
        ui.on_back(with(|s| {
            if let Some(page) = s.engine() {
                page.go_back();
            }
        }));
        ui.on_reload(with(|s| s.reload()));
        ui.on_forward(with(|s| {
            if let Some(page) = s.engine() {
                page.go_forward();
            }
        }));
        ui.on_zoom_reset(with(|s| s.zoom(|_| 1.0)));
        ui.on_toggle_star(with(|s| s.toggle_star()));
        ui.on_escape(with(|s| s.leave_bar()));
        ui.on_minimize(with(|s| s.window.set_minimized(true)));
        ui.on_toggle_maximize(with(|s| s.toggle_maximize()));
        ui.on_close_window(with(|s| s.exit_requested.set(true)));
        ui.on_start_drag(with(|s| s.start_drag()));
        ui.on_switch_engine(with(|s| s.switch_requested.set(true)));
        ui.on_notice_ok(with(|s| s.downloads.ok(s.ui())));
        ui.on_notice_dismiss(with(|s| s.downloads.dismiss(s.ui())));
        ui.on_open_downloads(with(|s| s.downloads.open_folder()));

        let weak = Rc::downgrade(self);
        ui.on_submit(move |text| {
            if let Some(state) = weak.upgrade() {
                let url = veloquin_core::resolve(&text);
                *state.https_guess.borrow_mut() =
                    veloquin_core::https_was_guessed(&text).then(|| url.clone());
                state.load(url);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_edited(move |text| {
            if let Some(state) = weak.upgrade() {
                state.update_suggestions(&text);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_choose(move |row| {
            if let Some(state) = weak.upgrade() {
                state.choose_suggestion(row);
            }
        });
    }

    fn ui(&self) -> &VeloquinUi {
        &self.ui.ui
    }

    /// La page affichée, derrière la couche « moteur » : Servo ou la WebView
    /// de secours.
    fn engine(&self) -> Option<Rc<dyn Engine>> {
        if let Some(page) = self.tabs.page() {
            return Some(Rc::new(ServoPage(page)));
        }
        let fallback = self.fallback.borrow().clone();
        fallback.map(|view| view as Rc<dyn Engine>)
    }

    fn engine_kind(&self) -> EngineKind {
        if self.fallback.borrow().is_some() {
            EngineKind::System
        } else {
            EngineKind::Servo
        }
    }

    fn open(self: &Rc<Self>, url: Url, focus_bar: bool) {
        let url = blocking::clean(url);
        let webview = WebViewBuilder::new(&self.servo, self.page_context.clone())
            .url(url.clone())
            .hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32))
            .delegate(self.clone())
            .user_content_manager(self.user_content.clone())
            .build();
        self.tabs.set_page(webview.clone());
        if self.hidden.get() {
            webview.hide();
        }
        self.show_url(&url);
        if focus_bar {
            self.ui().invoke_focus_bar();
        } else {
            webview.set_focused(true);
        }
    }

    /// Charge une URL dans l'onglet unique et rend la main à la page.
    fn load(&self, url: Url) {
        let url = blocking::clean(url);
        if let Some(page) = self.engine() {
            page.load(&url);
            self.show_url(&url);
        }
        self.leave_bar();
    }

    fn reload(&self) {
        if let Some(page) = self.engine() {
            page.reload();
        }
    }

    /// Change la taille d'affichage de la page (boutons − et +, Ctrl+−/=/0).
    fn zoom(&self, next: fn(f32) -> f32) {
        if let Some(page) = self.engine() {
            let zoom = next(page.zoom());
            page.set_zoom(zoom);
            self.ui()
                .set_zoom_percent(veloquin_core::zoom_percent(zoom));
            self.window.request_redraw();
        }
    }

    fn current_url(&self) -> Option<Url> {
        self.engine().and_then(|page| page.url())
    }

    /// Affiche l'adresse dans la barre (sauf pendant la saisie) et allume
    /// l'étoile si la page est en favori.
    fn show_url(&self, url: &Url) {
        let ui = self.ui();
        if !ui.get_bar_focused() {
            ui.set_address(display_url(url).into());
        }
        ui.set_bookmarked(self.bookmarks.borrow().contains(url.as_str()));
        ui.set_insecure(url.scheme() == "http");
        self.window.request_redraw();
    }

    /// Quitte la barre : l'adresse de la page revient, le clavier va à la page.
    fn leave_bar(&self) {
        self.leave_bar_and_focus(true);
    }

    /// Quitte la barre ; `focus_page` : rendre aussi le clavier à la page
    /// (inutile quand elle vient de le prendre d'elle-même).
    fn leave_bar_and_focus(&self, focus_page: bool) {
        let ui = self.ui();
        ui.invoke_leave_bar();
        self.suggestions.clear();
        self.suggested.borrow_mut().clear();
        if let Some(url) = self.current_url() {
            ui.set_address(display_url(&url).into());
        }
        if focus_page && let Some(page) = self.engine() {
            page.set_focused(true);
        }
        self.window.request_redraw();
    }

    fn focus_bar(&self) {
        self.ui().invoke_focus_bar();
        // En mode secours, le clavier revient de la WebView à la fenêtre.
        if let Some(page) = self.engine() {
            page.set_focused(false);
        }
        self.window.request_redraw();
    }

    fn toggle_star(&self) {
        let Some(url) = self.current_url() else {
            return;
        };
        let title = self.page_title.borrow().clone();
        let result = self.bookmarks.borrow_mut().toggle(url.as_str(), &title);
        match result {
            Ok(bookmarked) => self.ui().set_bookmarked(bookmarked),
            Err(error) => log::error!("favoris non enregistrés : {error}"),
        }
        self.window.request_redraw();
    }

    fn update_suggestions(&self, text: &str) {
        let bookmarks = self.bookmarks.borrow();
        let found = bookmarks.suggest(text);
        let rows: Vec<SuggestionRow> = found
            .iter()
            .filter_map(|s| {
                let bookmark = bookmarks.get(s.index)?;
                Some(SuggestionRow {
                    title: bookmark.title.as_str().into(),
                    url: short_url(&bookmark.url).into(),
                    strength: s.strength,
                })
            })
            .collect();
        *self.suggested.borrow_mut() = found.iter().map(|s| s.index).collect();
        self.suggestions.set_vec(rows);
        self.window.request_redraw();
    }

    fn choose_suggestion(&self, row: i32) {
        let index = usize::try_from(row)
            .ok()
            .and_then(|row| self.suggested.borrow().get(row).copied());
        let Some(index) = index else {
            return;
        };
        let url = self.bookmarks.borrow().get(index).map(|b| b.url.clone());
        if let Err(error) = self.bookmarks.borrow_mut().record_open(index) {
            log::error!("favoris non enregistrés : {error}");
        }
        if let Some(url) = url.and_then(|u| Url::parse(&u).ok()) {
            self.https_guess.borrow_mut().take();
            self.load(url);
        }
    }

    fn toggle_maximize(&self) {
        self.window.set_maximized(!self.window.is_maximized());
    }

    fn start_drag(&self) {
        let now = Instant::now();
        let double_click = self
            .last_drag_press
            .replace(Some(now))
            .is_some_and(|last| now.duration_since(last) < DOUBLE_CLICK);
        if double_click {
            self.last_drag_press.set(None);
            self.toggle_maximize();
        } else if let Err(error) = self.window.drag_window() {
            log::debug!("déplacement de la fenêtre impossible : {error}");
        }
        // Le système garde le clic pendant le déplacement : Slint ne voit
        // jamais le relâchement, on le lui donne.
        let position = self.cursor_position.get();
        self.ui.pointer_button(
            position.x,
            position.y,
            veloquin_ui::PointerEventButton::Left,
            false,
        );
    }

    fn handle_window_event(self: &Rc<Self>, event_loop: &ActiveEventLoop, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::Resized(size) => {
                log::debug!(
                    "taille de la fenêtre : {}x{}, réduite : {:?}",
                    size.width,
                    size.height,
                    self.window.is_minimized()
                );
                self.update_hidden();
                self.resized(size);
            }
            // Fenêtre entièrement couverte par une autre (X11, macOS) :
            // winit ne le signale pas sous Windows, où seule la réduction
            // compte.
            WindowEvent::Occluded(occluded) => {
                self.occluded.set(occluded);
                self.update_hidden();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.ui.set_scale_factor(scale_factor as f32);
                if let Some(page) = self.tabs.page() {
                    page.set_hidpi_scale_factor(Scale::new(scale_factor as f32));
                }
                self.resized(self.window.inner_size());
            }
            WindowEvent::Moved(_) => {
                if let Some(popup) = self.popup.borrow().as_ref()
                    && popup.is_visible()
                {
                    popup.place(&self.window);
                }
            }
            WindowEvent::Focused(focused) => {
                self.ui.set_active(focused);
                self.window.request_redraw();
                let bar_focused = self.ui().get_bar_focused();
                if let Some(page) = self.tabs.page() {
                    page.set_focused(focused && !bar_focused);
                } else if focused
                    && !bar_focused
                    && let Some(fallback) = self.fallback.borrow().as_ref()
                {
                    // Retour dans Veloquin (Alt+Tab) : le clavier va à la
                    // WebView, pas à la fenêtre qui la porte.
                    fallback.set_focused(true);
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers.set(modifiers.state()),
            WindowEvent::CursorMoved { position, .. } => self.pointer_moved(position),
            WindowEvent::CursorLeft { .. } => {
                if self.pointer_on_ui.replace(false) {
                    self.ui.pointer_exited();
                    self.window.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => self.mouse_button(state, button),
            WindowEvent::MouseWheel { delta, .. } => {
                let position = self.cursor_position.get();
                if self.pointer_on_ui.get() {
                    return;
                }
                // Ctrl + molette : taille d'affichage (plus de boutons − et +).
                if self.modifiers.get().control_key() {
                    let up = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y > 0.0,
                        MouseScrollDelta::PixelDelta(p) => p.y > 0.0,
                    };
                    self.zoom(if up {
                        veloquin_core::zoom_in
                    } else {
                        veloquin_core::zoom_out
                    });
                    return;
                }
                self.send(input::wheel(delta, self.page_point(position)));
            }
            WindowEvent::KeyboardInput { event, .. } => self.keyboard(event),
            _ => {}
        }
        if self.switch_requested.take() {
            self.switch_engine(event_loop);
        }
        if self.exit_requested.get() {
            event_loop.exit();
        }
    }

    fn resized(&self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return; // fenêtre réduite
        }
        self.window_context.resize(size);
        if let Some(page) = self.tabs.page() {
            page.resize(page_size(size, &self.ui));
        }
        if let Some(fallback) = self.fallback.borrow().as_ref() {
            fallback.set_bounds(self.page_bounds());
        }
        self.window.request_redraw();
    }

    fn redraw(&self) {
        // Rien à l'écran : on ne dessine pas. Tout est redessiné au retour.
        if self.hidden.get() {
            return;
        }
        if let Err(error) = self.window_context.make_current() {
            log::error!("make_current a échoué : {error:?}");
            return;
        }
        self.stats.redraws.set(self.stats.redraws.get() + 1);
        if self.page_dirty.replace(false)
            && let Some(page) = self.tabs.page()
        {
            self.stats.paints.set(self.stats.paints.get() + 1);
            page.paint();
        }
        let size = self.window.inner_size();
        let gl = self.window_context.glow_gl_api();
        self.ui.fit(size.width, size.height);
        let ui_size = self.ui.size();
        if let Some(pixels) = self.ui.render() {
            self.compositor
                .borrow_mut()
                .update_ui(&gl, ui_size.width, ui_size.height, &pixels);
            // Mode secours : les suggestions (sous la rangée) passent dans
            // leur propre fenêtre, au-dessus de la WebView.
            if let Some(popup) = self.popup.borrow_mut().as_mut() {
                popup.show(
                    &self.window,
                    &pixels,
                    ui_size.width,
                    ui_size.height,
                    self.ui.toolbar_height(),
                );
            }
        }
        self.compositor.borrow().compose(
            &self.window_context,
            &self.page_context,
            self.ui.toolbar_height(),
        );
    }

    /// Fenêtre réduite ou couverte (`true`), ou de nouveau visible : met la
    /// page en veille ou la réveille, quel que soit le moteur. La WebView
    /// fantôme (téléchargements) n'est pas touchée : elle travaille hors
    /// écran.
    /// Réduite ou couverte ? Vérifié à chaque événement de taille et à la
    /// fin de chaque tour de boucle : sous Windows, l'état réduit se lit
    /// directement (`IsIconic`), sans dépendre de l'ordre des messages.
    fn update_hidden(&self) {
        let minimized = self.window.is_minimized() == Some(true);
        self.set_hidden(minimized || self.occluded.get());
    }

    fn set_hidden(&self, hidden: bool) {
        if self.hidden.replace(hidden) == hidden {
            return;
        }
        log::info!(
            "fenêtre {} : page {}",
            if hidden { "cachée" } else { "visible" },
            if hidden { "en veille" } else { "réveillée" }
        );
        if let Some(page) = self.engine() {
            page.set_hidden(hidden);
        }
        if !hidden {
            // L'image de la page a pu être retirée pendant la veille.
            self.page_dirty.set(true);
            self.window.request_redraw();
        }
    }

    /// Point de la page sous le pointeur : la page commence sous la rangée.
    fn page_point(&self, position: PhysicalPosition<f64>) -> PhysicalPosition<f64> {
        PhysicalPosition::new(position.x, position.y - self.ui.toolbar_height() as f64)
    }

    fn pointer_moved(&self, position: PhysicalPosition<f64>) {
        self.cursor_position.set(position);

        let edge = self.resize_edge_at(position);
        self.resize_edge.set(edge);
        if let Some(edge) = edge {
            self.window.set_cursor(resize_cursor(edge));
            self.window.set_cursor_visible(true);
            return;
        }

        let on_ui = self.ui.contains(position.y);
        if on_ui {
            self.ui.pointer_moved(position.x, position.y);
            self.window.set_cursor(CursorIcon::Default);
            self.window.request_redraw();
        } else {
            if self.pointer_on_ui.get() {
                self.ui.pointer_exited();
                self.window.request_redraw();
            }
            self.send(input::mouse_move(self.page_point(position)));
        }
        self.pointer_on_ui.set(on_ui);
    }

    fn mouse_button(&self, state: ElementState, button: MouseButton) {
        let position = self.cursor_position.get();
        if state == ElementState::Pressed
            && button == MouseButton::Left
            && let Some(edge) = self.resize_edge.get()
        {
            if let Err(error) = self.window.drag_resize_window(edge) {
                log::debug!("redimensionnement impossible : {error}");
            }
            return;
        }
        if self.ui.contains(position.y) {
            if let Some(button) = slint_button(button) {
                self.ui.pointer_button(
                    position.x,
                    position.y,
                    button,
                    state == ElementState::Pressed,
                );
                self.window.request_redraw();
            }
            // Mode secours : un clic dans la barre lui donne le clavier, que
            // la WebView garde sinon.
            if state == ElementState::Pressed
                && self.ui().get_bar_focused()
                && let Some(fallback) = self.fallback.borrow().as_ref()
            {
                fallback.focus_parent();
            }
            return;
        }
        // Clic dans la page : la barre rend la main.
        if state == ElementState::Pressed && self.ui().get_bar_focused() {
            self.leave_bar();
        }
        self.send(input::mouse_button(
            state,
            button,
            self.page_point(position),
        ));
    }

    fn keyboard(&self, event: KeyEvent) {
        if self.handle_shortcut(&event) {
            return;
        }
        let modifiers = self.modifiers.get();
        let bar_focused = self.ui().get_bar_focused();
        let is_modifier = matches!(
            event.logical_key,
            Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super)
        );
        // Slint suit l'état des touches de modification par ses propres
        // événements : il les reçoit toujours.
        if (bar_focused || is_modifier)
            && let Some(text) = keys::to_slint(&event, modifiers.control_key())
        {
            self.ui
                .key(text, event.state == ElementState::Pressed, event.repeat);
            self.window.request_redraw();
        }
        if !bar_focused {
            self.send(input::keyboard(&event, modifiers));
        }
    }

    /// Raccourcis du navigateur. Retourne `true` si la touche est consommée.
    fn handle_shortcut(&self, event: &KeyEvent) -> bool {
        if event.state != ElementState::Pressed {
            return false;
        }
        let modifiers = self.modifiers.get();
        let letter = |wanted: &str| {
            matches!(&event.logical_key, Key::Character(c) if c.eq_ignore_ascii_case(wanted))
                || keys::to_slint(event, modifiers.control_key())
                    .is_some_and(|t| t.eq_ignore_ascii_case(wanted))
        };
        let ctrl = modifiers.control_key() && !modifiers.alt_key();
        let alt = modifiers.alt_key() && !modifiers.control_key();
        let page = self.engine();

        if (ctrl && letter("l"))
            || (alt && letter("d"))
            || event.logical_key == Key::Named(NamedKey::F6)
        {
            self.focus_bar();
            return true;
        }
        if ctrl && letter("d") {
            self.toggle_star();
            return true;
        }
        if event.logical_key == Key::Named(NamedKey::F5) || (ctrl && letter("r")) {
            self.reload();
            return true;
        }
        if ctrl {
            // Ctrl+= ou Ctrl++ agrandit, Ctrl+− réduit, Ctrl+0 remet à 100 %.
            // Touches physiques en plus : sur un clavier AZERTY, le 0 de la
            // rangée des chiffres donne « à » sans Maj.
            use winit::keyboard::{KeyCode, PhysicalKey};
            let physical = match event.physical_key {
                PhysicalKey::Code(code) => Some(code),
                PhysicalKey::Unidentified(_) => None,
            };
            let zoom: Option<fn(f32) -> f32> = match (&event.logical_key, physical) {
                (Key::Character(c), _) if c == "=" || c == "+" => Some(veloquin_core::zoom_in),
                (_, Some(KeyCode::NumpadAdd)) => Some(veloquin_core::zoom_in),
                (Key::Character(c), _) if c == "-" => Some(veloquin_core::zoom_out),
                (_, Some(KeyCode::NumpadSubtract)) => Some(veloquin_core::zoom_out),
                (Key::Character(c), _) if c == "0" => Some(|_| 1.0),
                (_, Some(KeyCode::Digit0 | KeyCode::Numpad0)) => Some(|_| 1.0),
                _ => None,
            };
            if let Some(next) = zoom {
                self.zoom(next);
                return true;
            }
        }
        let Some(page) = page else {
            return false;
        };
        match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) if alt => {
                page.go_back();
                true
            }
            Key::Named(NamedKey::ArrowRight) if alt => {
                page.go_forward();
                true
            }
            _ => false,
        }
    }

    fn resize_edge_at(&self, position: PhysicalPosition<f64>) -> Option<ResizeDirection> {
        if self.window.is_maximized() {
            return None;
        }
        let size = self.window.inner_size();
        let (w, h) = (size.width as f64, size.height as f64);
        let left = position.x < RESIZE_BORDER;
        let right = position.x >= w - RESIZE_BORDER;
        let top = position.y < RESIZE_BORDER;
        let bottom = position.y >= h - RESIZE_BORDER;
        Some(match (left, right, top, bottom) {
            (true, _, true, _) => ResizeDirection::NorthWest,
            (_, true, true, _) => ResizeDirection::NorthEast,
            (true, _, _, true) => ResizeDirection::SouthWest,
            (_, true, _, true) => ResizeDirection::SouthEast,
            (true, ..) => ResizeDirection::West,
            (_, true, ..) => ResizeDirection::East,
            (_, _, true, _) => ResizeDirection::North,
            (_, _, _, true) => ResizeDirection::South,
            _ => return None,
        })
    }

    /// Un tour de boucle : Servo, l'auxiliaire des nouvelles fenêtres, le
    /// blocage pub, les événements de la WebView de secours.
    fn turn(&self) {
        self.stats.turns.set(self.stats.turns.get() + 1);
        self.servo.spin_event_loop();
        self.tabs.collect_popup();
        let page = self.engine();
        self.blocking.poll(page.as_deref());
        self.handle_fallback_events();
        let (changed, pages) = self.downloads.poll(self.ui());
        if changed {
            self.window.request_redraw();
        }
        for page in pages {
            self.open_ghost(page);
        }
        self.poll_ghost();
    }

    /// Ouvre une page de téléchargement dans la WebView fantôme.
    fn open_ghost(&self, request: veloquin_download::Request) {
        // En mode secours, Servo n'a plus les cookies de la page : la page
        // de téléchargement ne mènerait à rien.
        if self.fallback.borrow().is_some() {
            self.downloads.ghost_timed_out(&request);
            return;
        }
        let host: Weak<dyn GhostHost> = self.self_weak.borrow().clone();
        self.ghost.open(
            &self.servo,
            &self.page_context,
            &self.user_content,
            host,
            request,
        );
    }

    /// Lâche le fantôme fini ou trop lent, ouvre la page suivante.
    fn poll_ghost(&self) {
        let (next, end) = self.ghost.poll();
        if let Some(GhostEnd::TimedOut(request)) = end {
            self.downloads.ghost_timed_out(&request);
        }
        if let Some(next) = next {
            self.open_ghost(next);
        }
    }

    fn send(&self, event: servo::InputEvent) {
        if matches!(
            event,
            servo::InputEvent::MouseButton(_) | servo::InputEvent::Keyboard(_)
        ) {
            self.last_page_gesture.set(Some(Instant::now()));
        }
        if let Some(page) = self.tabs.page() {
            page.notify_input_event(event);
        }
    }

    /// Prochain réveil pour l'interface (curseur qui clignote, animation).
    fn next_wakeup(&self) -> Option<Instant> {
        // Fenêtre cachée : l'indicateur de chargement et le curseur de la
        // barre ne réveillent plus la boucle. Les minuteurs de Slint
        // rattrapent leur retard au retour.
        let ui = if self.hidden.get() {
            None
        } else {
            self.ui.next_wakeup().map(|delay| Instant::now() + delay)
        };
        // Fin du délai de la WebView fantôme.
        match (ui, self.ghost.deadline()) {
            (Some(ui), Some(ghost)) => Some(ui.min(ghost)),
            (ui, ghost) => ui.or(ghost),
        }
    }
}

impl AppState {
    /// Emplacement de la page dans la fenêtre : tout sous la rangée.
    fn page_bounds(&self) -> Bounds {
        let size = page_size(self.window.inner_size(), &self.ui);
        Bounds {
            x: 0,
            y: self.ui.toolbar_height() as i32,
            width: size.width,
            height: size.height,
        }
    }

    /// Clic sur l'icône « moteur » : Servo ⇄ WebView du système.
    ///
    /// Décision de ChatCarbo : la bascule vient toujours de l'utilisateur ;
    /// tout est effacé sauf l'adresse de la page (cookies, stockage, cache,
    /// historique Précédent/Suivant) ; les favoris ne sont jamais touchés ;
    /// chaque lancement repart sur Servo.
    fn switch_engine(self: &Rc<Self>, event_loop: &ActiveEventLoop) {
        let url = self
            .current_url()
            .unwrap_or_else(|| veloquin_core::resolve(""));
        let target = self.engine_kind().other();
        log::info!("bascule de moteur vers {} : {url}", target.name());
        self.leave_bar_and_focus(false);
        self.https_guess.borrow_mut().take();
        // Nouvelle session : tout ce que l'ancien moteur enverrait encore
        // (événements, résultats de scripts) est ignoré.
        self.engine_session.set(self.engine_session.get() + 1);
        self.fallback_events.borrow_mut().clear();
        match target {
            EngineKind::System => {
                self.ghost.close();
                self.tabs.close_all();
                self.forget_servo_data();
                // La WebView part dans un dossier de données neuf, à elle :
                // le ménage d'une WebView précédente, peut-être encore en
                // cours, ne peut pas toucher ses fichiers.
                match SystemWebView::new(
                    &self.window,
                    self.page_bounds(),
                    &url,
                    self.fallback_hooks(),
                ) {
                    Ok(view) => {
                        if self.hidden.get() {
                            view.set_hidden(true);
                        }
                        *self.fallback.borrow_mut() = Some(Rc::new(view));
                        if self.popup.borrow().is_none() {
                            match SuggestionPopup::new(event_loop, &self.window) {
                                Ok(popup) => *self.popup.borrow_mut() = Some(popup),
                                Err(error) => log::warn!("{error}"),
                            }
                        }
                    }
                    Err(error) => {
                        // Rien d'autre à faire que rester sur Servo.
                        log::error!("WebView du système indisponible : {error}");
                        self.open(url, false);
                    }
                }
            }
            EngineKind::Servo => {
                if let Some(mut popup) = self.popup.borrow_mut().take() {
                    popup.hide();
                }
                // Lâcher la WebView ferme ses processus ; son dossier de
                // données est effacé dès que ses fichiers sont libérés, dans
                // un thread à part.
                self.fallback.borrow_mut().take();
                self.downloads.webview_closed(self.ui());
                // Le cache HTTP de Servo est vidé une seconde fois au retour :
                // les chargements de l'ancienne page, coupés à la bascule, ont
                // pu y laisser des réponses inachevées après le premier
                // effacement (images cassées au retour, vu sous Windows).
                self.servo.network_manager().clear_cache();
                self.open(url, false);
            }
        }
        self.reset_page_state();
    }

    /// Oublie tout ce que Servo garde des sites visités : cookies, stockage
    /// local et de session, cache HTTP.
    fn forget_servo_data(&self) {
        let sites = self.servo.site_data_manager();
        let names: Vec<String> = sites
            .site_data(StorageType::all())
            .iter()
            .map(|site| site.name())
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        sites.clear_site_data(&names, StorageType::all());
        sites.clear_cookies(None);
        self.servo.network_manager().clear_cache();
    }

    /// Nouvelle page, nouveau moteur : la rangée repart de zéro.
    fn reset_page_state(&self) {
        let kind = self.engine_kind();
        let ui = self.ui();
        ui.set_fallback_engine(kind == EngineKind::System);
        ui.set_loading(false);
        ui.set_can_go_back(false);
        ui.set_can_go_forward(false);
        ui.set_zoom_percent(100);
        self.page_title.borrow_mut().clear();
        self.blocking.page_started();
        if let Some(url) = self.current_url() {
            self.show_url(&url);
        }
        self.window.request_redraw();
    }

    /// Branchements de la WebView de secours : blocage pub, nettoyage des
    /// liens, et événements mis en file pour le tour suivant.
    fn fallback_hooks(&self) -> veloquin_webview::Hooks {
        let blocking = self.blocking.clone();
        let queue = self.fallback_events.clone();
        let waker = self.fallback_waker.clone_box();
        let session = self.engine_session.get();
        veloquin_webview::Hooks {
            should_block: Rc::new(move |url, page, kind| {
                blocking.should_block_url(url, page, kind)
            }),
            clean_url: veloquin_adblock::clean_url,
            on_event: Rc::new(move |event| {
                queue.borrow_mut().push((session, event));
                waker.wake();
            }),
        }
    }

    /// Traite les événements de la WebView de secours.
    fn handle_fallback_events(&self) {
        let events = std::mem::take(&mut *self.fallback_events.borrow_mut());
        if events.is_empty() {
            return;
        }
        let Some(page) = self.engine().filter(|e| e.kind() == EngineKind::System) else {
            return;
        };
        use veloquin_webview::Event;
        let session = self.engine_session.get();
        for (from, event) in events {
            if from != session {
                log::debug!("événement d'une ancienne WebView ignoré : {event:?}");
                continue;
            }
            match event {
                Event::UrlChanged(url) => self.show_url(&url),
                Event::TitleChanged(title) => self.set_page_title(title),
                Event::LoadStarted => {
                    self.blocking.page_started();
                    self.ui().set_loading(true);
                }
                Event::HeadParsed => self.blocking.inject_cosmetics(page.as_ref()),
                Event::LoadFinished => {
                    self.blocking.inject_cosmetics(page.as_ref());
                    self.ui().set_loading(false);
                    self.update_history(page.as_ref());
                }
                Event::HistoryChanged => self.update_history(page.as_ref()),
                Event::Open(url) => {
                    self.https_guess.borrow_mut().take();
                    self.load(url);
                }
                Event::Shortcut(shortcut) => match shortcut {
                    Shortcut::FocusBar => self.focus_bar(),
                    Shortcut::ToggleStar => self.toggle_star(),
                    Shortcut::ZoomIn => self.zoom(veloquin_core::zoom_in),
                    Shortcut::ZoomOut => self.zoom(veloquin_core::zoom_out),
                    Shortcut::ZoomReset => self.zoom(|_| 1.0),
                },
                Event::ZoomChanged(zoom) => {
                    self.ui()
                        .set_zoom_percent(veloquin_core::zoom_percent(zoom));
                }
                Event::DownloadStarted(name) => self.downloads.report_started(self.ui(), name),
                Event::DownloadEnded { name, path, ok } => {
                    self.downloads.report(match (path, ok) {
                        (Some(path), true) => veloquin_download::Outcome::Finished { name, path },
                        _ => veloquin_download::Outcome::Failed {
                            name,
                            reason: veloquin_download::Failure::Network,
                        },
                    });
                }
                // Clic dans la page : la barre rend la main.
                Event::Focused => {
                    if self.ui().get_bar_focused() {
                        self.leave_bar_and_focus(false);
                    }
                }
            }
        }
        self.window.request_redraw();
    }

    fn update_history(&self, page: &dyn Engine) {
        self.ui().set_can_go_back(page.can_go_back());
        self.ui().set_can_go_forward(page.can_go_forward());
    }

    fn set_page_title(&self, title: String) {
        let title = title.trim().to_owned();
        self.window.set_title(&if title.is_empty() {
            APP_NAME.to_owned()
        } else {
            format!("{title} · {APP_NAME}")
        });
        *self.page_title.borrow_mut() = title;
    }

    /// Souris et clavier dans la fenêtre des suggestions (mode secours) :
    /// renvoyés à l'interface, décalés de la hauteur de la rangée.
    fn handle_popup_event(&self, event: WindowEvent) {
        let top = match self.popup.borrow().as_ref() {
            Some(popup) => f64::from(popup.top),
            None => return,
        };
        match event {
            WindowEvent::RedrawRequested => {
                if let Some(popup) = self.popup.borrow_mut().as_mut() {
                    popup.present();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let position = PhysicalPosition::new(position.x, position.y + top);
                self.cursor_position.set(position);
                self.pointer_on_ui.set(true);
                self.ui.pointer_moved(position.x, position.y);
                self.window.request_redraw();
            }
            WindowEvent::CursorLeft { .. } => {
                self.ui.pointer_exited();
                self.window.request_redraw();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let position = self.cursor_position.get();
                if let Some(button) = slint_button(button) {
                    self.ui.pointer_button(
                        position.x,
                        position.y,
                        button,
                        state == ElementState::Pressed,
                    );
                    self.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers.set(modifiers.state()),
            WindowEvent::KeyboardInput { event, .. } => self.keyboard(event),
            _ => {}
        }
    }
}

impl AppState {
    /// Pages d'erreur de Servo 0.8 (badcert.html, neterror.html), repérées
    /// à leur titre : Servo ne prévient pas l'application d'un échec.
    fn maybe_fall_back_to_http(&self, title: &str) {
        if !matches!(title, "Certificate error" | "Error loading page") {
            return;
        }
        let Some(guess) = self.https_guess.borrow_mut().take() else {
            return;
        };
        let same_site = self
            .current_url()
            .is_some_and(|url| url.host_str() == guess.host_str());
        if let (true, Some(fallback)) = (same_site, veloquin_core::http_fallback(&guess)) {
            log::info!("{guess} a échoué en HTTPS, nouvel essai : {fallback}");
            self.load(fallback);
        }
    }
}

impl AppState {
    /// Fin de chargement : si Servo montre sa page « Unknown content type »,
    /// c'est un fichier qu'il ne sait pas afficher. On revient à la page
    /// d'avant et on le retélécharge.
    fn detect_unknown_content(&self, webview: &WebView) {
        if !self.page_title.borrow().trim().is_empty() {
            return;
        }
        let weak = self.self_weak.borrow().clone();
        let page = webview.clone();
        ServoPage(webview.clone()).run_script(
            downloads::UNKNOWN_CONTENT_PROBE.to_owned(),
            Box::new(move |result| {
                let Some(mime) = result.filter(|mime| !mime.is_empty()) else {
                    return;
                };
                let (Some(state), Some(url)) = (weak.upgrade(), page.url()) else {
                    return;
                };
                // Résultat arrivé après un changement de page ou de moteur.
                if !state.is_current(&page) {
                    return;
                }
                log::info!("Servo n'affiche pas {url} ({mime}) : téléchargement");
                let started = state
                    .downloads
                    .start_after_servo_page(&state.servo, url, None);
                // Retour à la page d'avant, sauf si ce fichier vient déjà de
                // partir : cette page le relance toute seule (boucle).
                if started && page.can_go_back() {
                    page.go_back(1);
                } else {
                    page.load(Url::parse("about:blank").expect("adresse fixe"));
                }
            }),
        );
    }
}

impl GhostHost for AppState {
    fn ghost_found(&self, url: Url, referrer: Option<Url>) {
        self.downloads.start_found(&self.servo, url, referrer);
    }

    fn ghost_should_block(&self, webview: &WebView, request: &servo::WebResourceRequest) -> bool {
        self.blocking.should_block(webview, request)
    }
}

impl OpenInPage for AppState {
    fn open_in_page(&self, url: Url) {
        self.tabs.popup_redirected();
        self.https_guess.borrow_mut().take();
        self.load(url);
    }
}

impl AppState {
    /// `webview` est-il la page affichée ? Les notifications d'une page
    /// lâchée (bascule de moteur, nouvelle page) peuvent arriver en retard :
    /// elles ne doivent pas toucher la rangée ni la page en cours.
    fn is_current(&self, webview: &WebView) -> bool {
        let current = self.tabs.page().as_ref() == Some(webview);
        if !current {
            log::debug!("notification d'une page déjà fermée ignorée");
        }
        current
    }
}

impl WebViewDelegate for AppState {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.stats.frames.set(self.stats.frames.get() + 1);
        self.page_dirty.set(true);
        // Fenêtre cachée : pas de dessin. Servo redemande une image à
        // chaque tour tant que `paint` n'est pas appelé : demander un dessin
        // ici ferait tourner la boucle à vide (un cœur à 100 %, vu en P4).
        // L'image est peinte au retour de la fenêtre (`set_hidden`).
        if self.hidden.get() {
            return;
        }
        self.window.request_redraw();
    }

    fn notify_url_changed(&self, webview: WebView, url: Url) {
        if !self.is_current(&webview) {
            return;
        }
        self.show_url(&url);
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        if !self.is_current(&webview) {
            return;
        }
        match status {
            LoadStatus::Started => self.blocking.page_started(),
            LoadStatus::HeadParsed => {
                self.blocking.inject_cosmetics(&ServoPage(webview.clone()));
            }
            LoadStatus::Complete => {
                self.blocking.inject_cosmetics(&ServoPage(webview.clone()));
                self.detect_unknown_content(&webview);
            }
            LoadStatus::Stopped => {}
        }
        self.ui().set_loading(!matches!(
            status,
            LoadStatus::Complete | LoadStatus::Stopped
        ));
        self.window.request_redraw();
    }

    fn notify_history_changed(&self, webview: WebView, _entries: Vec<Url>, _current: usize) {
        if !self.is_current(&webview) {
            return;
        }
        self.ui().set_can_go_back(webview.can_go_back());
        self.ui().set_can_go_forward(webview.can_go_forward());
        self.window.request_redraw();
    }

    fn notify_page_title_changed(&self, webview: WebView, title: Option<String>) {
        if !self.is_current(&webview) {
            return;
        }
        let title = title.unwrap_or_default();
        self.maybe_fall_back_to_http(title.trim());
        self.set_page_title(title);
    }

    fn notify_cursor_changed(&self, webview: WebView, cursor: Cursor) {
        if !self.is_current(&webview) {
            return;
        }
        if self.pointer_on_ui.get() || self.resize_edge.get().is_some() {
            return;
        }
        match cursor::to_winit(cursor) {
            Some(icon) => {
                self.window.set_cursor(icon);
                self.window.set_cursor_visible(true);
            }
            None => self.window.set_cursor_visible(false),
        }
    }

    /// Onglet unique : `window.open()` et `target="_blank"` s'ouvrent ici.
    fn request_create_new(&self, parent: WebView, request: CreateNewWebViewRequest) {
        if !self.is_current(&parent) {
            return;
        }
        // Décision de ChatCarbo : une ouverture qui ne suit pas un clic ou une
        // touche de l'utilisateur dans la page est ignorée (pop-up de pub).
        // Servo 0.8 ne transmet pas l'« activation utilisateur » : on la
        // mesure nous-mêmes. Un geste ne sert qu'une fois, comme dans le
        // standard HTML. Abandonner la requête répond `None` : window.open()
        // renvoie null.
        let recent = self
            .last_page_gesture
            .take()
            .is_some_and(|at| at.elapsed() <= USER_GESTURE_WINDOW);
        if !recent {
            log::info!("ouverture de fenêtre sans clic de l'utilisateur : ignorée");
            return;
        }
        let target: Weak<dyn OpenInPage> = self.self_weak.borrow().clone();
        self.tabs.catch_popup(request, &self.page_context, target);
    }

    /// Chaque requête de la page passe ici avant de partir sur le réseau.
    fn load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
        let request = load.request();
        log::trace!(
            "requête {:?} {} (page : {}, redirection : {})",
            request.destination,
            request.url,
            request.is_for_main_frame,
            request.is_redirect
        );
        if request.is_for_main_frame {
            if !request.is_redirect {
                self.downloads
                    .navigation(request.url.as_url(), request.method.as_str());
            }
            // La page elle-même n'est jamais bloquée, mais un lien porteur de
            // paramètres de pistage est nettoyé. Les redirections HTTP sont
            // nettoyées plus bas, dans la pile réseau (filtre posé au
            // démarrage, vendor/servo-net) : Servo 0.8 donne ici l'adresse
            // d'origine, pas celle de destination (docs/servo-api.md).
            if request.method.as_str() == "GET"
                && let Some(cleaned) = veloquin_adblock::clean_url(request.url.as_url())
            {
                log::debug!("paramètres de pistage retirés : {}", request.url);
                let url = request.url.as_url().clone();
                let mut intercepted = load.intercept(blocking::redirect_response(url));
                intercepted.send_body_data(blocking::redirect_body(&cleaned));
                intercepted.finish();
                return;
            }
            // Lien vers un fichier (.zip, .exe, .pdf…) : « 204 No Content »
            // annule la navigation, la page reste affichée, et le fichier
            // est retéléchargé à part (voir downloads.rs).
            if request.method.as_str() == "GET"
                && !request.is_redirect
                && (veloquin_download::looks_like_download(request.url.as_url())
                    || self.downloads.is_known(request.url.as_url()))
            {
                let url = request.url.as_url().clone();
                log::info!("lien vers un fichier : {url}");
                load.intercept(
                    WebResourceResponse::new(url.clone()).status_code(http::StatusCode::NO_CONTENT),
                )
                .finish();
                let page = webview.url();
                self.downloads.start_link(&self.servo, url, page.clone());
                if let Some(page) = page {
                    self.show_url(&page);
                }
                self.ui().set_loading(false);
            }
            return;
        }
        if self.blocking.should_block(&webview, load.request()) {
            let url = load.request().url.as_url().clone();
            load.intercept(WebResourceResponse::new(url)).cancel();
        }
        // Sinon, la requête lâchée part normalement.
    }

    /// Permissions sensibles (position, notifications, caméra, micro…) :
    /// toujours refusées avec Servo, qui n'a pas de question à poser à
    /// l'utilisateur. Refus explicite, sans dépendre du choix par défaut de
    /// Servo (qui refuse aussi aujourd'hui).
    fn request_permission(&self, _: WebView, request: PermissionRequest) {
        log::info!("permission {:?} refusée", request.feature());
        request.deny();
    }

    /// Messages de la console. Ceux du script des liens `<a download>`
    /// (préfixe secret) sont des fichiers demandés par la page.
    fn show_console_message(&self, webview: WebView, _level: ConsoleLogLevel, message: String) {
        if !self.is_current(&webview) && !self.ghost.is(&webview) {
            return;
        }
        let Some(file) = self.page_files.handle(&message) else {
            log::trace!("console de la page : {message}");
            return;
        };
        match file {
            PageFile::Link { url, name } => {
                self.downloads
                    .start_page_link(&self.servo, url, name, webview.url());
            }
            PageFile::Bytes {
                name,
                content_type,
                bytes,
            } => self.downloads.save_page_file(&name, &content_type, bytes),
            PageFile::Failed { name } => self.downloads.report_no_file(name),
        }
    }

    /// Décision de ChatCarbo : un plantage du rendu recharge la page.
    fn notify_crashed(&self, webview: WebView, reason: String, _backtrace: Option<String>) {
        if !self.is_current(&webview) {
            return;
        }
        log::error!("Le rendu a planté ({reason}), rechargement de la page.");
        webview.reload();
    }
}

impl ApplicationHandler<WakerEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let App::Initial {
            waker,
            start_url,
            focus_bar,
        } = self
        else {
            return;
        };
        match AppState::new(event_loop, waker.clone()) {
            Ok(state) => {
                log::info!("{APP_NAME} {VERSION}, page de départ : {start_url}");
                state.open(start_url.clone(), *focus_bar);
                *self = App::Running(state);
            }
            Err(error) => {
                log::error!("Démarrage impossible : {error}");
                eprintln!("Veloquin : démarrage impossible : {error}");
                *self = App::Exiting;
                event_loop.exit();
            }
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if let (App::Running(state), StartCause::ResumeTimeReached { .. }) = (&*self, cause) {
            state.window.request_redraw();
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: WakerEvent) {
        if let App::Running(state) = self {
            state.turn();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let App::Running(state) = self {
            state.turn();
            let is_popup = state
                .popup
                .borrow()
                .as_ref()
                .is_some_and(|popup| popup.id() == id);
            if is_popup {
                state.handle_popup_event(event);
            } else {
                state.handle_window_event(event_loop, event);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let App::Running(state) = self {
            state.update_hidden();
            state
                .stats
                .report(state.hidden.get(), state.ui().get_loading());
            event_loop.set_control_flow(match state.next_wakeup() {
                Some(when) => ControlFlow::WaitUntil(when),
                None => ControlFlow::Wait,
            });
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // On lâche les WebView avant Servo, puis Servo avant la fenêtre et le
        // contexte de rendu.
        if let App::Running(state) = std::mem::replace(self, App::Exiting) {
            state.popup.borrow_mut().take();
            state.fallback.borrow_mut().take();
            state.downloads.shutdown();
            state.ghost.close();
            state.tabs.close_all();
            if state.window_context.make_current().is_ok() {
                let gl = state.window_context.glow_gl_api();
                state.compositor.borrow_mut().destroy(&gl);
            }
            // Lâcher Servo ferme la base SQLite du cache avant l'effacement.
            if Rc::strong_count(&state) > 1 {
                log::warn!("état encore référencé à la fermeture : cache peut-être ouvert");
            }
            drop(state);
        }
        cache::wipe();
        // Les processus de WebView2 se ferment un peu après la WebView.
        veloquin_webview::wipe_data(Duration::from_secs(3));
    }
}

/// Ce que fait la boucle, compté pour le journal `debug` : une page
/// statique ne doit produire ni tours, ni dessins (diagnostic P4).
#[derive(Default)]
struct LoopStats {
    turns: Cell<u32>,
    redraws: Cell<u32>,
    paints: Cell<u32>,
    frames: Cell<u32>,
    since: Cell<Option<Instant>>,
}

impl LoopStats {
    /// Au plus une ligne toutes les 5 s, seulement en `RUST_LOG=veloquin=debug`.
    fn report(&self, hidden: bool, loading: bool) {
        if !log::log_enabled!(log::Level::Debug) {
            return;
        }
        let since = *self.since.get().get_or_insert_with(Instant::now);
        self.since.set(Some(since));
        let elapsed = since.elapsed();
        if elapsed < Duration::from_secs(5) {
            return;
        }
        log::debug!(
            "boucle, {:.1} s : {} tours, {} dessins, {} peintures de la page, {} images de Servo ; cachée : {hidden}, chargement : {loading}",
            elapsed.as_secs_f32(),
            self.turns.take(),
            self.redraws.take(),
            self.paints.take(),
            self.frames.take(),
        );
        self.since.set(Some(Instant::now()));
    }
}

/// Taille de la page : la fenêtre moins la rangée du haut.
fn page_size(window: PhysicalSize<u32>, ui: &UiLayer) -> PhysicalSize<u32> {
    PhysicalSize::new(
        window.width.max(1),
        window.height.saturating_sub(ui.toolbar_height()).max(1),
    )
}

/// Adresse affichée dans la barre.
fn display_url(url: &Url) -> String {
    url.as_str().to_owned()
}

/// Adresse courte sous un favori : sans schéma ni « www. » ni « / » final.
fn short_url(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.strip_suffix('/').unwrap_or(rest).to_owned()
}

/// Fichier des favoris : `%APPDATA%\Veloquin\bookmarks.vlqb` sous Windows,
/// `~/.local/share/veloquin/bookmarks.vlqb` sous Linux.
fn load_bookmarks() -> Bookmarks {
    let Some(dir) = dirs::data_dir() else {
        log::warn!("pas de dossier de données : favoris gardés en mémoire seulement");
        return Bookmarks::in_memory();
    };
    let name = if cfg!(windows) {
        "Veloquin"
    } else {
        "veloquin"
    };
    let path = dir.join(name).join("bookmarks.vlqb");
    match Bookmarks::load(path.clone()) {
        Ok(bookmarks) => bookmarks,
        Err(error) => {
            // Ne jamais écraser un fichier qu'on ne sait pas lire.
            log::error!(
                "{} illisible ({error}) : favoris en mémoire seulement",
                path.display()
            );
            Bookmarks::in_memory()
        }
    }
}

fn slint_button(button: MouseButton) -> Option<veloquin_ui::PointerEventButton> {
    use veloquin_ui::PointerEventButton as B;
    Some(match button {
        MouseButton::Left => B::Left,
        MouseButton::Right => B::Right,
        MouseButton::Middle => B::Middle,
        MouseButton::Back => B::Back,
        MouseButton::Forward => B::Forward,
        MouseButton::Other(_) => return None,
    })
}

fn resize_cursor(edge: ResizeDirection) -> CursorIcon {
    match edge {
        ResizeDirection::East => CursorIcon::EResize,
        ResizeDirection::West => CursorIcon::WResize,
        ResizeDirection::North => CursorIcon::NResize,
        ResizeDirection::South => CursorIcon::SResize,
        ResizeDirection::NorthEast => CursorIcon::NeResize,
        ResizeDirection::NorthWest => CursorIcon::NwResize,
        ResizeDirection::SouthEast => CursorIcon::SeResize,
        ResizeDirection::SouthWest => CursorIcon::SwResize,
    }
}

#[cfg(test)]
mod tests {
    use super::short_url;

    #[test]
    fn adresse_courte() {
        assert_eq!(short_url("https://www.github.com/"), "github.com");
        assert_eq!(
            short_url("https://fr.wikipedia.org/wiki/Rust"),
            "fr.wikipedia.org/wiki/Rust"
        );
    }
}
