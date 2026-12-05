/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Veloquin, phase P0 : une fenêtre winit, un `WebView` Servo, une page.
//!
//! Usage : `veloquin [adresse ou recherche]`. Sans argument, ouvre
//! DuckDuckGo.
//!
//! Raccourcis : Alt+← précédent, Alt+→ suivant, F5 ou Ctrl+R recharger.

// Pas de console noire derrière la fenêtre en release sous Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::rc::Rc;

use euclid::Scale;
use servo::{
    Cursor, Opts, RenderingContext, Servo, ServoBuilder, Theme, WebView, WebViewBuilder,
    WebViewDelegate, WindowRenderingContext,
};
use url::Url;
use veloquin_platform::{Waker, WakerEvent, cursor, input};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{Window, WindowId};

const APP_NAME: &str = "Veloquin";
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> Result<(), Box<dyn Error>> {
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
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

enum App {
    /// Avant le premier `resumed` : pas encore de fenêtre.
    Initial {
        waker: Waker,
        start_url: Url,
    },
    Running(Rc<AppState>),
    Exiting,
}

/// État de la fenêtre et du moteur. Sert aussi de délégué du `WebView`.
struct AppState {
    window: Window,
    servo: Servo,
    rendering_context: Rc<WindowRenderingContext>,
    /// Veloquin est mono-onglet : un seul `WebView`.
    webview: RefCell<Option<WebView>>,
    cursor_position: Cell<PhysicalPosition<f64>>,
    modifiers: Cell<ModifiersState>,
}

impl AppState {
    fn new(event_loop: &ActiveEventLoop, waker: Waker) -> Result<Rc<Self>, Box<dyn Error>> {
        let attributes = Window::default_attributes()
            .with_title(APP_NAME)
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_theme(Some(winit::window::Theme::Dark));
        let window = event_loop.create_window(attributes)?;

        let display_handle = event_loop.display_handle()?;
        let window_handle = window.window_handle()?;
        let rendering_context = Rc::new(
            WindowRenderingContext::new(display_handle, window_handle, window.inner_size())
                .map_err(|error| format!("contexte de rendu OpenGL impossible : {error:?}"))?,
        );
        rendering_context
            .make_current()
            .map_err(|error| format!("make_current a échoué : {error:?}"))?;

        // Zéro trace : aucun dossier de configuration, donc cookies, HSTS et
        // cache d'authentification restent en RAM, et pas de cache HTTP sur
        // disque. Ne PAS activer `temporary_storage` : dans Servo 0.8.0 il
        // crée justement un cache HTTP SQLite dans le dossier temporaire.
        // Détails dans docs/servo-api.md.
        let opts = Opts {
            config_dir: None,
            temporary_storage: false,
            ..Opts::default()
        };
        let servo = ServoBuilder::default()
            .opts(opts)
            .event_loop_waker(Box::new(waker))
            .build();
        // Installe le logger global (env_logger, lu dans RUST_LOG) : ne pas
        // en installer un autre avant, sinon Servo panique.
        servo.setup_logging();

        Ok(Rc::new(Self {
            window,
            servo,
            rendering_context,
            webview: RefCell::new(None),
            cursor_position: Cell::new(PhysicalPosition::new(0.0, 0.0)),
            modifiers: Cell::new(ModifiersState::empty()),
        }))
    }

    fn open(self: &Rc<Self>, url: Url) {
        let webview = WebViewBuilder::new(&self.servo, self.rendering_context.clone())
            .url(url)
            .hidpi_scale_factor(Scale::new(self.window.scale_factor() as f32))
            .delegate(self.clone())
            .build();
        webview.notify_theme_change(Theme::Dark);
        webview.set_focused(true);
        *self.webview.borrow_mut() = Some(webview);
    }

    fn webview(&self) -> Option<WebView> {
        self.webview.borrow().clone()
    }

    fn handle_window_event(&self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Some(webview) = self.webview() {
                    webview.paint();
                    self.rendering_context.present();
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(webview) = self.webview() {
                    webview.resize(size);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(webview) = self.webview() {
                    webview.set_hidpi_scale_factor(Scale::new(scale_factor as f32));
                }
            }
            WindowEvent::Focused(focused) => {
                if let Some(webview) = self.webview() {
                    webview.set_focused(focused);
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers.set(modifiers.state()),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_position.set(position);
                self.send(input::mouse_move(position));
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.send(input::mouse_button(
                    state,
                    button,
                    self.cursor_position.get(),
                ));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.send(input::wheel(delta, self.cursor_position.get()));
            }
            WindowEvent::KeyboardInput { event, .. } if !self.handle_shortcut(&event) => {
                self.send(input::keyboard(&event, self.modifiers.get()));
            }
            _ => {}
        }
    }

    /// Raccourcis du navigateur. Retourne `true` si la touche est consommée.
    fn handle_shortcut(&self, event: &KeyEvent) -> bool {
        if event.state != ElementState::Pressed {
            return false;
        }
        let Some(webview) = self.webview() else {
            return false;
        };
        let modifiers = self.modifiers.get();
        let ctrl_r = modifiers.control_key()
            && matches!(&event.logical_key, Key::Character(c) if c.eq_ignore_ascii_case("r"));
        match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) if modifiers.alt_key() => {
                if webview.can_go_back() {
                    webview.go_back(1);
                }
                true
            }
            Key::Named(NamedKey::ArrowRight) if modifiers.alt_key() => {
                if webview.can_go_forward() {
                    webview.go_forward(1);
                }
                true
            }
            Key::Named(NamedKey::F5) => {
                webview.reload();
                true
            }
            _ if ctrl_r => {
                webview.reload();
                true
            }
            _ => false,
        }
    }

    fn send(&self, event: servo::InputEvent) {
        if let Some(webview) = self.webview() {
            webview.notify_input_event(event);
        }
    }
}

impl WebViewDelegate for AppState {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.window.request_redraw();
    }

    fn notify_page_title_changed(&self, _: WebView, title: Option<String>) {
        let title = match title.as_deref().map(str::trim) {
            Some(title) if !title.is_empty() => format!("{title} · {APP_NAME}"),
            _ => APP_NAME.to_owned(),
        };
        self.window.set_title(&title);
    }

    fn notify_cursor_changed(&self, _: WebView, cursor: Cursor) {
        match cursor::to_winit(cursor) {
            Some(icon) => {
                self.window.set_cursor(icon);
                self.window.set_cursor_visible(true);
            }
            None => self.window.set_cursor_visible(false),
        }
    }

    /// Décision de ChatCarbo : un plantage du rendu recharge la page.
    fn notify_crashed(&self, webview: WebView, reason: String, _backtrace: Option<String>) {
        log::error!("Le rendu a planté ({reason}), rechargement de la page.");
        webview.reload();
    }
}

impl ApplicationHandler<WakerEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let App::Initial { waker, start_url } = self else {
            return;
        };
        match AppState::new(event_loop, waker.clone()) {
            Ok(state) => {
                log::info!("{APP_NAME} {VERSION}, page de départ : {start_url}");
                state.open(start_url.clone());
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

    fn user_event(&mut self, _: &ActiveEventLoop, _: WakerEvent) {
        if let App::Running(state) = self {
            state.servo.spin_event_loop();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let App::Running(state) = self {
            state.servo.spin_event_loop();
            state.handle_window_event(event_loop, event);
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // On lâche le WebView avant Servo, puis Servo avant la fenêtre et le
        // contexte de rendu.
        if let App::Running(state) = std::mem::replace(self, App::Exiting) {
            state.webview.borrow_mut().take();
        }
    }
}
