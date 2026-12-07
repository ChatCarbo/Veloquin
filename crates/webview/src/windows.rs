/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! WebView2 (Windows), par wry, plus quelques appels directs à l'API COM
//! de WebView2 pour ce que wry n'expose pas.

use std::cell::RefCell;
use std::rc::Rc;

use url::Url;
use veloquin_core::ResourceKind;
use veloquin_core::{Engine, EngineKind, ScriptCallback};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, DOMContentLoadedEventHandler, ExecuteScriptCompletedHandler,
    FocusChangedEventHandler, HistoryChangedEventHandler, NewWindowRequestedEventHandler,
    SourceChangedEventHandler, WebResourceRequestedEventHandler, ZoomFactorChangedEventHandler,
    take_pwstr,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MAPVK_VK_TO_CHAR, MapVirtualKeyW, VIRTUAL_KEY, VK_ADD, VK_CONTROL, VK_F6, VK_MENU,
    VK_NUMPAD0, VK_OEM_MINUS, VK_OEM_PLUS, VK_SUBTRACT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, SW_HIDE, SW_SHOWNOACTIVATE, SetWindowLongPtrW, ShowWindow,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use windows_core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowAttributes};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{
    PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
    WebViewExtWindows,
};

use crate::{Bounds, Event, Hooks, Shortcut};

/// Version du runtime WebView2 installé, ou `None` s'il manque.
pub fn runtime_version() -> Option<String> {
    let mut version = PWSTR::null();
    // SAFETY : appel documenté de WebView2Loader, la chaîne est libérée par
    // `take_pwstr`.
    let result =
        unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) };
    match result {
        Ok(()) => Some(take_pwstr(version)).filter(|v| !v.is_empty()),
        Err(error) => {
            log::warn!("runtime WebView2 introuvable : {error}");
            None
        }
    }
}

pub struct Inner {
    webview: WebView,
    /// Gardé pour la durée de vie de la WebView.
    _context: WebContext,
}

/// État partagé avec les gestionnaires d'événements de WebView2.
struct Shared {
    hooks: Hooks,
    /// Adresse de la page principale (dernière navigation acceptée) : sert à
    /// reconnaître la requête de la page elle-même, jamais bloquée, et les
    /// requêtes tierces.
    page_url: RefCell<Option<Url>>,
}

impl Shared {
    fn send(&self, event: Event) {
        (self.hooks.on_event)(event);
    }
}

fn rect(bounds: Bounds) -> Rect {
    Rect {
        position: PhysicalPosition::new(bounds.x, bounds.y).into(),
        size: PhysicalSize::new(bounds.width.max(1), bounds.height.max(1)).into(),
    }
}

impl Inner {
    pub fn new(parent: &Window, bounds: Bounds, url: &Url, hooks: Hooks) -> Result<Self, String> {
        let dir = crate::data_dir().ok_or("pas de dossier de données pour la WebView")?;
        std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        let mut context = WebContext::new(Some(dir));
        let shared = Rc::new(Shared {
            hooks,
            page_url: RefCell::new(None),
        });

        let on_navigation = shared.clone();
        let on_load = shared.clone();
        let on_title = shared.clone();
        let on_download = shared.clone();
        let on_download_end = shared.clone();
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(url.as_str())
            .with_bounds(rect(bounds))
            // InPrivate : cookies, cache et stockage restent en mémoire.
            .with_incognito(true)
            // Ctrl + molette zoome dans la WebView (le pourcentage de la
            // barre suit par ZoomFactorChanged) ; Ctrl+± et Ctrl+0 sont
            // attrapés par Veloquin avant elle (AcceleratorKeyPressed).
            .with_hotkeys_zoom(true)
            .with_devtools(false)
            .with_general_autofill_enabled(false)
            .with_background_color((0xff, 0xff, 0xff, 0xff))
            .with_focused(true)
            .with_navigation_handler(move |uri| on_navigation.navigation_starting(&uri))
            .with_on_page_load_handler(move |event, uri| {
                on_load.send(match event {
                    PageLoadEvent::Started => Event::LoadStarted,
                    PageLoadEvent::Finished => Event::LoadFinished,
                });
                if let Ok(url) = Url::parse(&uri) {
                    on_load.send(Event::UrlChanged(url));
                }
            })
            .with_document_title_changed_handler(move |title| {
                on_title.send(Event::TitleChanged(title));
            })
            // Téléchargements : WebView2 les fait lui-même (cookies de la
            // session, formulaires, blob:), sans son panneau. Le fichier va
            // dans Téléchargements sous un nom libre ; Veloquin affiche sa
            // fenêtre de fin. Un téléchargement en cours est annulé quand la
            // WebView se ferme (bascule ou fermeture), et Chromium efface
            // alors le fichier inachevé.
            .with_download_started_handler(move |_uri, path| {
                if path.as_os_str().is_empty() {
                    return false;
                }
                *path = crate::unique_path(path);
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                on_download.send(Event::DownloadStarted(name));
                true
            })
            .with_download_completed_handler(move |uri, path, ok| {
                let name = path
                    .as_deref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| uri.rsplit('/').next().unwrap_or_default().to_owned());
                on_download_end.send(Event::DownloadEnded { name, path, ok });
            })
            .with_browser_accelerator_keys(true)
            .with_default_context_menus(true);
        let webview = builder
            .build_as_child(parent)
            .map_err(|error| format!("WebView2 : {error}"))?;

        // SAFETY : appels COM sur le thread de l'interface, celui qui a créé
        // la WebView, avec des objets vivants.
        unsafe { attach(&webview, &shared) }.map_err(|error| format!("WebView2 : {error}"))?;
        log::info!("WebView2 {} prête", runtime_version().unwrap_or_default());
        Ok(Self {
            webview,
            _context: context,
        })
    }

    pub fn set_bounds(&self, bounds: Bounds) {
        if let Err(error) = self.webview.set_bounds(rect(bounds)) {
            log::debug!("WebView2 non replacée : {error}");
        }
    }

    pub fn focus_parent(&self) {
        if let Err(error) = self.webview.focus_parent() {
            log::debug!("clavier non rendu à la fenêtre : {error}");
        }
    }
}

impl Shared {
    /// Toute navigation de la page principale, redirections comprises.
    /// Retourne `false` pour l'annuler.
    fn navigation_starting(&self, uri: &str) -> bool {
        let Ok(url) = Url::parse(uri) else {
            return true;
        };
        if let Some(cleaned) = (self.hooks.clean_url)(&url) {
            log::debug!("paramètres de pistage retirés : {url}");
            self.send(Event::Open(cleaned));
            return false;
        }
        *self.page_url.borrow_mut() = Some(url);
        true
    }

    fn resource_kind(&self, context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT, url: &Url) -> ResourceKind {
        match context {
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => {
                if self.page_url.borrow().as_ref() == Some(url) {
                    ResourceKind::MainFrame
                } else {
                    ResourceKind::SubFrame
                }
            }
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => ResourceKind::Stylesheet,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => ResourceKind::Image,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_TEXT_TRACK => ResourceKind::Media,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => ResourceKind::Font,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => ResourceKind::Script,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE => ResourceKind::XmlHttpRequest,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING
            | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_CSP_VIOLATION_REPORT => ResourceKind::Ping,
            _ => ResourceKind::Other,
        }
    }

    /// Faut-il bloquer cette requête ?
    fn should_block(&self, uri: &str, context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> bool {
        let Ok(url) = Url::parse(uri) else {
            return false;
        };
        if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
            return false;
        }
        let kind = self.resource_kind(context, &url);
        if kind == ResourceKind::MainFrame {
            return false;
        }
        let page = self.page_url.borrow().clone();
        (self.hooks.should_block)(&url, page.as_ref(), kind)
    }
}

/// Branche les gestionnaires que wry n'expose pas.
unsafe fn attach(webview: &WebView, shared: &Rc<Shared>) -> windows_core::Result<()> {
    let core = webview.webview();
    let controller = webview.controller();
    let environment = webview.environment();
    let mut token = Default::default();

    unsafe {
        // Pas de mots de passe enregistrés, pas de barre d'état de WebView2
        // inutile : rien qui garde une trace.
        if let Ok(settings) = core.Settings()?.cast::<ICoreWebView2Settings4>() {
            let _ = settings.SetIsPasswordAutosaveEnabled(false);
        }

        // Protection contre le pistage de WebView2 au niveau strict : bloque
        // aussi une bonne part des cookies tiers, comme Servo dans Veloquin.
        if let Ok(core13) = core.cast::<ICoreWebView2_13>()
            && let Ok(profile) = core13.Profile()
            && let Ok(profile3) = profile.cast::<ICoreWebView2Profile3>()
        {
            let _ = profile3
                .SetPreferredTrackingPreventionLevel(COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT);
        }

        // Blocage pub : toutes les requêtes, iframes et workers compris
        // quand le runtime le permet (ICoreWebView2_22).
        let filter = HSTRING::from("*");
        match core.cast::<ICoreWebView2_22>() {
            Ok(core22) => core22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                &filter,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?,
            Err(_) => {
                core.AddWebResourceRequestedFilter(&filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?
            }
        }
        let blocker = shared.clone();
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let request = args.Request()?;
                let mut uri = PWSTR::null();
                request.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut context)?;
                if blocker.should_block(&uri, context) {
                    log::debug!("bloqué (WebView2) : {uri}");
                    let response = environment.CreateWebResourceResponse(
                        None,
                        403,
                        &HSTRING::from("Blocked"),
                        &HSTRING::new(),
                    )?;
                    args.SetResponse(&response)?;
                }
                Ok(())
            })),
            &mut token,
        )?;

        // Nouvelles fenêtres : wry les refuse toutes (aucun gestionnaire
        // donné). On ouvre dans l'onglet unique celles qui suivent un clic.
        let opener = shared.clone();
        core.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                args.SetHandled(true)?;
                let mut user = BOOL::default();
                args.IsUserInitiated(&mut user)?;
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                if !user.as_bool() {
                    log::info!("ouverture de fenêtre sans clic de l'utilisateur : ignorée");
                } else if let Ok(url) = Url::parse(&uri) {
                    opener.send(Event::Open(url));
                }
                Ok(())
            })),
            &mut token,
        )?;

        // Adresse qui change sans navigation (history.pushState).
        let source = shared.clone();
        core.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |core, _| {
                let Some(core) = core else { return Ok(()) };
                let mut uri = PWSTR::null();
                core.Source(&mut uri)?;
                if let Ok(url) = Url::parse(&take_pwstr(uri)) {
                    source.send(Event::UrlChanged(url));
                }
                Ok(())
            })),
            &mut token,
        )?;

        let history = shared.clone();
        core.add_HistoryChanged(
            &HistoryChangedEventHandler::create(Box::new(move |_, _| {
                history.send(Event::HistoryChanged);
                Ok(())
            })),
            &mut token,
        )?;

        if let Ok(core2) = core.cast::<ICoreWebView2_2>() {
            let head = shared.clone();
            core2.add_DOMContentLoaded(
                &DOMContentLoadedEventHandler::create(Box::new(move |_, _| {
                    head.send(Event::HeadParsed);
                    Ok(())
                })),
                &mut token,
            )?;
        }

        let focus = shared.clone();
        controller.add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                focus.send(Event::Focused);
                Ok(())
            })),
            &mut token,
        )?;

        let zoom = shared.clone();
        controller.add_ZoomFactorChanged(
            &ZoomFactorChangedEventHandler::create(Box::new(move |controller, _| {
                let Some(controller) = controller else {
                    return Ok(());
                };
                let mut factor = 1.0;
                controller.ZoomFactor(&mut factor)?;
                zoom.send(Event::ZoomChanged(factor as f32));
                Ok(())
            })),
            &mut token,
        )?;

        let keys = shared.clone();
        controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                args.KeyEventKind(&mut kind)?;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                {
                    return Ok(());
                }
                let mut key = 0u32;
                args.VirtualKey(&mut key)?;
                let ctrl = GetKeyState(i32::from(VK_CONTROL.0)) < 0;
                let alt = GetKeyState(i32::from(VK_MENU.0)) < 0;
                if let Some(shortcut) = shortcut_for(key, ctrl, alt) {
                    args.SetHandled(true)?;
                    keys.send(Event::Shortcut(shortcut));
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

/// Raccourci de Veloquin pour cette touche (code virtuel Windows), d'après
/// le caractère qu'elle donne dans la disposition du clavier : sur un
/// clavier AZERTY, le « - » est sur la touche 6.
fn shortcut_for(key: u32, ctrl: bool, alt: bool) -> Option<Shortcut> {
    let ctrl_only = ctrl && !alt;
    let alt_only = alt && !ctrl;
    if key == u32::from(VK_F6.0) && !ctrl && !alt {
        return Some(Shortcut::FocusBar);
    }
    // SAFETY : simple traduction par la disposition du clavier courante.
    let character = unsafe { MapVirtualKeyW(key, MAPVK_VK_TO_CHAR) } & 0x7fff;
    let character = char::from_u32(character)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let is = |vk: VIRTUAL_KEY| key == u32::from(vk.0);
    match character {
        'l' if ctrl_only => Some(Shortcut::FocusBar),
        'd' if alt_only => Some(Shortcut::FocusBar),
        'd' if ctrl_only => Some(Shortcut::ToggleStar),
        '=' | '+' if ctrl_only => Some(Shortcut::ZoomIn),
        '-' if ctrl_only => Some(Shortcut::ZoomOut),
        _ if ctrl_only && (is(VK_ADD) || is(VK_OEM_PLUS)) => Some(Shortcut::ZoomIn),
        _ if ctrl_only && (is(VK_SUBTRACT) || is(VK_OEM_MINUS)) => Some(Shortcut::ZoomOut),
        // Touche 0 de la rangée des chiffres (« à » sans Maj en AZERTY).
        _ if ctrl_only && (key == u32::from(b'0') || is(VK_NUMPAD0)) => Some(Shortcut::ZoomReset),
        _ => None,
    }
}

impl Engine for Inner {
    fn kind(&self) -> EngineKind {
        EngineKind::System
    }

    fn url(&self) -> Option<Url> {
        self.webview
            .url()
            .ok()
            .and_then(|url| Url::parse(&url).ok())
    }

    fn load(&self, url: &Url) {
        if let Err(error) = self.webview.load_url(url.as_str()) {
            log::warn!("WebView2 : {url} non chargée : {error}");
        }
    }

    fn reload(&self) {
        let _ = self.webview.reload();
    }

    fn can_go_back(&self) -> bool {
        self.webview.can_go_back().unwrap_or(false)
    }

    fn can_go_forward(&self) -> bool {
        self.webview.can_go_forward().unwrap_or(false)
    }

    fn go_back(&self) {
        let _ = self.webview.go_back();
    }

    fn go_forward(&self) {
        let _ = self.webview.go_forward();
    }

    fn zoom(&self) -> f32 {
        let mut factor = 1.0;
        // SAFETY : lecture COM sur le thread de la WebView.
        match unsafe { self.webview.controller().ZoomFactor(&mut factor) } {
            Ok(()) => factor as f32,
            Err(_) => 1.0,
        }
    }

    fn set_zoom(&self, zoom: f32) {
        let _ = self.webview.zoom(f64::from(zoom));
    }

    fn set_focused(&self, focused: bool) {
        let result = if focused {
            self.webview.focus()
        } else {
            self.webview.focus_parent()
        };
        if let Err(error) = result {
            log::debug!("WebView2 : focus non changé : {error}");
        }
    }

    fn run_script(&self, script: String, callback: ScriptCallback) {
        // Le résultat arrive encodé en JSON : une chaîne est entre guillemets.
        // Appel COM direct : wry demande un rappel `Send`, inutile ici (le
        // résultat revient sur le thread de l'interface).
        let core = self.webview.webview();
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
            let value = match (result, serde_json::from_str(&json)) {
                (Ok(()), Ok(serde_json::Value::String(text))) => Some(text),
                _ => None,
            };
            callback(value);
            Ok(())
        }));
        // SAFETY : appel COM sur le thread de la WebView.
        if let Err(error) = unsafe { core.ExecuteScript(&HSTRING::from(script), &handler) } {
            log::debug!("WebView2 : script non exécuté : {error}");
        }
    }
}

fn hwnd(window: &Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as _)),
        _ => None,
    }
}

pub fn popup_attributes(owner: &Window, attributes: WindowAttributes) -> WindowAttributes {
    use winit::platform::windows::WindowAttributesExtWindows;
    let attributes = attributes.with_skip_taskbar(true);
    match owner.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => attributes.with_owner_window(handle.hwnd.get()),
        _ => attributes,
    }
}

pub fn show_popup(popup: &Window, visible: bool) {
    let Some(hwnd) = hwnd(popup) else {
        popup.set_visible(visible);
        return;
    };
    // SAFETY : `hwnd` est la fenêtre vivante de winit.
    unsafe {
        if visible {
            // Un clic dans les suggestions ne doit pas prendre le clavier à la
            // barre d'adresse.
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let wanted = style | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize;
            if style != wanted {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
            }
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        } else {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raccourcis() {
        assert_eq!(
            shortcut_for(u32::from(VK_F6.0), false, false),
            Some(Shortcut::FocusBar)
        );
        assert_eq!(
            shortcut_for(u32::from(VK_ADD.0), true, false),
            Some(Shortcut::ZoomIn)
        );
        assert_eq!(
            shortcut_for(u32::from(VK_NUMPAD0.0), true, false),
            Some(Shortcut::ZoomReset)
        );
        assert_eq!(shortcut_for(u32::from(VK_ADD.0), false, false), None);
    }
}
