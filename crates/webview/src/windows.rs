/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! WebView2 (Windows), par wry, plus quelques appels directs à l'API COM
//! de WebView2 pour ce que wry n'expose pas.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use url::Url;
use veloquin_core::ResourceKind;
use veloquin_core::{Engine, EngineKind, ScriptCallback};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, DOMContentLoadedEventHandler, ExecuteScriptCompletedHandler,
    FocusChangedEventHandler, HistoryChangedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, SourceChangedEventHandler,
    WebResourceRequestedEventHandler, ZoomFactorChangedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{E_FAIL, HWND};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MAPVK_VK_TO_CHAR, MapVirtualKeyW, VIRTUAL_KEY, VK_ADD, VK_CONTROL, VK_F6, VK_MENU,
    VK_NUMPAD0, VK_OEM_MINUS, VK_OEM_PLUS, VK_SUBTRACT,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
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
    webview: std::mem::ManuallyDrop<WebView>,
    /// Gardé pour la durée de vie de la WebView.
    _context: WebContext,
    shared: Rc<Shared>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // La WebView d'abord : ses téléchargements en cours sont annulés.
        // SAFETY : `webview` n'est plus utilisé après.
        unsafe { std::mem::ManuallyDrop::drop(&mut self.webview) };
        // Puis les fichiers vides réservés pour eux. Un fichier que
        // WebView2 a déjà rempli n'est jamais touché.
        for (_, reserved) in self.shared.reserved.borrow_mut().drain(..) {
            crate::release_reserved(&reserved);
        }
    }
}

/// État partagé avec les gestionnaires d'événements de WebView2.
struct Shared {
    hooks: Hooks,
    /// Adresse de la page principale (dernière navigation acceptée) : sert à
    /// reconnaître les requêtes tierces.
    page_url: RefCell<Option<Url>>,
    /// Navigation de la page principale annoncée par `NavigationStarting`
    /// et dont la requête n'est pas encore passée. WebView2 ne dit pas, dans
    /// `WebResourceRequested`, quel cadre fait la requête : la première
    /// requête `DOCUMENT` vers cette adresse est celle de la page, et elle
    /// seule. Une iframe qui charge la même adresse ensuite est filtrée comme
    /// toute iframe.
    pending_main: RefCell<Option<Url>>,
    /// Téléchargements en cours : adresse et fichier réservé (vide tant que
    /// WebView2 n'a pas fini). Les réservations restantes sont effacées
    /// quand la WebView se ferme (téléchargement annulé).
    reserved: RefCell<Vec<(String, PathBuf)>>,
}

/// Ce que `WebResourceRequested` fait d'une requête.
#[derive(Debug, PartialEq)]
enum Verdict {
    Allow,
    Block,
    /// Page principale en GET avec des paramètres de pistage : remplacée
    /// par une page qui repart vers l'adresse nettoyée.
    Redirect(Url),
}

/// Même adresse, sans tenir compte du fragment (`#…`) : il est dans
/// l'adresse de la navigation mais jamais dans celle de la requête.
fn same_document(a: &Url, b: &Url) -> bool {
    a[..url::Position::AfterQuery] == b[..url::Position::AfterQuery]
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
    pub fn new(
        parent: &Window,
        bounds: Bounds,
        url: &Url,
        hooks: Hooks,
        dir: &std::path::Path,
    ) -> Result<Self, String> {
        let mut context = WebContext::new(Some(dir.to_owned()));
        // La première adresse est attendue d'emblée : sa requête peut partir
        // avant que nos gestionnaires soient branchés.
        let shared = Rc::new(Shared {
            hooks,
            page_url: RefCell::new(Some(url.clone())),
            pending_main: RefCell::new(Some(url.clone())),
            reserved: RefCell::new(Vec::new()),
        });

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
            .with_download_started_handler(move |uri, path| {
                if path.as_os_str().is_empty() {
                    return false;
                }
                // Nom réservé atomiquement : jamais un fichier existant
                // écrasé (WebView2 écraserait le chemin donné). Sans nom
                // libre, le téléchargement est refusé.
                let Some(reserved) = crate::reserve_path(path) else {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    on_download.send(Event::DownloadEnded {
                        name,
                        path: None,
                        ok: false,
                    });
                    return false;
                };
                *path = reserved;
                on_download.reserved.borrow_mut().push((uri, path.clone()));
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                on_download.send(Event::DownloadStarted(name));
                true
            })
            .with_download_completed_handler(move |uri, path, ok| {
                // Fin (réussie ou non) : la réservation est rendue ; en cas
                // d'échec, le fichier vide réservé est effacé.
                let reserved = {
                    let mut list = on_download_end.reserved.borrow_mut();
                    let index = list.iter().position(|(from, reserved)| match &path {
                        Some(path) => reserved == path,
                        None => *from == uri,
                    });
                    index.map(|index| list.remove(index).1)
                };
                if !ok && let Some(reserved) = &reserved {
                    crate::release_reserved(reserved);
                }
                let name = path
                    .as_deref()
                    .or(reserved.as_deref())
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
            webview: std::mem::ManuallyDrop::new(webview),
            _context: context,
            shared,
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
    ///
    /// Le nettoyage des paramètres de pistage se fait d'ordinaire dans
    /// `WebResourceRequested`, qui connaît la méthode : seule une requête GET
    /// est remplacée, jamais un formulaire envoyé en POST. Une redirection
    /// HTTP, elle, n'y repasse pas forcément : elle est nettoyée ici, en
    /// annulant puis en rouvrant l'adresse propre. Une redirection garde
    /// presque toujours la méthode GET (301, 302, 303) ; seules 307 et 308
    /// gardent un POST, cas rare que WebView2 ne permet pas de distinguer
    /// ici.
    fn navigation_starting(&self, url: Url, redirected: bool) -> bool {
        if redirected && let Some(cleaned) = (self.hooks.clean_url)(&url) {
            log::debug!("paramètres de pistage retirés (redirection) : {url}");
            self.send(Event::Open(cleaned));
            return false;
        }
        *self.page_url.borrow_mut() = Some(url.clone());
        *self.pending_main.borrow_mut() = Some(url);
        true
    }

    fn resource_kind(context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> ResourceKind {
        match context {
            // La page principale est reconnue avant (voir `verdict`) : tout
            // autre document est un cadre.
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => ResourceKind::SubFrame,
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

    /// Que faire de cette requête ?
    fn verdict(
        &self,
        uri: &str,
        method: &str,
        context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT,
    ) -> Verdict {
        let Ok(url) = Url::parse(uri) else {
            return Verdict::Allow;
        };
        if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
            return Verdict::Allow;
        }
        if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
            let mut pending = self.pending_main.borrow_mut();
            if pending
                .as_ref()
                .is_some_and(|expected| same_document(expected, &url))
            {
                // La page elle-même : jamais bloquée, nettoyée si GET.
                let expected = pending.take().unwrap_or(url);
                if method.eq_ignore_ascii_case("GET")
                    && let Some(cleaned) = (self.hooks.clean_url)(&expected)
                {
                    return Verdict::Redirect(cleaned);
                }
                return Verdict::Allow;
            }
        }
        let kind = Self::resource_kind(context);
        let page = self.page_url.borrow().clone();
        if (self.hooks.should_block)(&url, page.as_ref(), kind) {
            Verdict::Block
        } else {
            Verdict::Allow
        }
    }
}

/// Branche les gestionnaires que wry n'expose pas.
unsafe fn attach(webview: &WebView, shared: &Rc<Shared>) -> windows_core::Result<()> {
    let core = webview.webview();
    let controller = webview.controller();
    let environment = webview.environment();
    let mut token = Default::default();

    unsafe {
        // Obligatoire : le mode InPrivate (rien d'écrit sur disque de ce que
        // les sites gardent). S'il n'est pas confirmé, la WebView est refusée
        // et Veloquin reste sur Servo.
        let profile = core
            .cast::<ICoreWebView2_13>()
            .and_then(|core13| core13.Profile())
            .map_err(|error| {
                windows_core::Error::new(
                    E_FAIL,
                    format!("mode InPrivate invérifiable ({error}) : moteur de secours refusé"),
                )
            })?;
        let mut in_private = BOOL::default();
        profile.IsInPrivateModeEnabled(&mut in_private)?;
        if !in_private.as_bool() {
            return Err(windows_core::Error::new(
                E_FAIL,
                "mode InPrivate inactif : moteur de secours refusé",
            ));
        }

        // Souhaitables, sans être bloquantes : pas de mots de passe
        // enregistrés (le profil InPrivate n'en garderait pas, de toute
        // façon) et protection contre le pistage de WebView2 au niveau
        // strict, en plus des filtres de Veloquin. Un échec est signalé dans
        // le journal, jamais ignoré en silence.
        match password_autosave_off(&core) {
            Ok(()) => {}
            Err(error) => log::warn!("WebView2 : enregistrement des mots de passe : {error}"),
        }
        match strict_tracking_prevention(&profile) {
            Ok(()) => {}
            Err(error) => log::warn!("WebView2 : protection anti-pistage dégradée : {error}"),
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
                let mut method = PWSTR::null();
                request.Method(&mut method)?;
                let method = take_pwstr(method);
                match blocker.verdict(&uri, &method, context) {
                    Verdict::Allow => {}
                    Verdict::Block => {
                        log::debug!("bloqué (WebView2) : {uri}");
                        let response = environment.CreateWebResourceResponse(
                            None,
                            403,
                            &HSTRING::from("Blocked"),
                            &HSTRING::new(),
                        )?;
                        args.SetResponse(&response)?;
                    }
                    Verdict::Redirect(cleaned) => {
                        log::debug!("paramètres de pistage retirés : {uri}");
                        let page = veloquin_core::redirect_page(&cleaned);
                        let body = SHCreateMemStream(Some(page.as_bytes()));
                        let response = environment.CreateWebResourceResponse(
                            body.as_ref(),
                            200,
                            &HSTRING::from("OK"),
                            &HSTRING::from(
                                "Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store",
                            ),
                        )?;
                        args.SetResponse(&response)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;

        // Navigations de la page principale (liens, formulaires,
        // redirections, Précédent…).
        let navigation = shared.clone();
        core.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let Ok(url) = Url::parse(&take_pwstr(uri)) else {
                    return Ok(());
                };
                let mut redirected = BOOL::default();
                args.IsRedirected(&mut redirected)?;
                if !navigation.navigation_starting(url, redirected.as_bool()) {
                    args.SetCancel(true)?;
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

        // Permissions sensibles (spec, « Permissions ») : refusées par
        // défaut, sans question. Seules la caméra, le micro et l'accès à un
        // fichier choisi par l'utilisateur gardent la question de WebView2,
        // qui demande à chaque fois une confirmation explicite. Rien n'est
        // retenu d'une fois sur l'autre.
        core.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                let state = permission_state(kind);
                if state == COREWEBVIEW2_PERMISSION_STATE_DENY {
                    log::info!("permission {} refusée", kind.0);
                }
                if let Ok(args3) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                    let _ = args3.SetSavesInProfile(false);
                }
                args.SetState(state)?;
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

/// Réponse de Veloquin à une demande de permission de la page.
/// `DEFAULT` = WebView2 pose la question à l'utilisateur.
fn permission_state(kind: COREWEBVIEW2_PERMISSION_KIND) -> COREWEBVIEW2_PERMISSION_STATE {
    match kind {
        COREWEBVIEW2_PERMISSION_KIND_CAMERA
        | COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
        | COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
        // Lecture automatique des médias : réglage de confort, pas une
        // donnée personnelle ; WebView2 applique sa règle habituelle.
        COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY => COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
        // Position, notifications, presse-papiers, capteurs, MIDI, polices
        // installées (empreinte), gestion des fenêtres, téléchargements
        // multiples, et tout type inconnu ou ajouté plus tard.
        _ => COREWEBVIEW2_PERMISSION_STATE_DENY,
    }
}

/// Désactive l'enregistrement des mots de passe et vérifie qu'il l'est.
unsafe fn password_autosave_off(core: &ICoreWebView2) -> windows_core::Result<()> {
    unsafe {
        let settings = core.Settings()?.cast::<ICoreWebView2Settings4>()?;
        settings.SetIsPasswordAutosaveEnabled(false)?;
        let mut enabled = BOOL::default();
        settings.IsPasswordAutosaveEnabled(&mut enabled)?;
        if enabled.as_bool() {
            return Err(windows_core::Error::new(E_FAIL, "toujours actif"));
        }
    }
    Ok(())
}

/// Protection contre le pistage de WebView2 au niveau strict (bloque aussi
/// une bonne part des cookies tiers, comme Servo dans Veloquin), vérifiée.
unsafe fn strict_tracking_prevention(profile: &ICoreWebView2Profile) -> windows_core::Result<()> {
    unsafe {
        let profile3 = profile.cast::<ICoreWebView2Profile3>()?;
        profile3
            .SetPreferredTrackingPreventionLevel(COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT)?;
        let mut level = COREWEBVIEW2_TRACKING_PREVENTION_LEVEL::default();
        profile3.PreferredTrackingPreventionLevel(&mut level)?;
        if level != COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT {
            return Err(windows_core::Error::new(
                E_FAIL,
                format!("niveau {} au lieu de strict", level.0),
            ));
        }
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

    fn set_hidden(&self, hidden: bool) {
        // WebView2 cachée : Chromium ralentit lui-même les minuteurs de la
        // page (1 Hz) et ne dessine plus. On lui demande en plus de rendre
        // le plus de mémoire possible au système tant qu'elle est cachée.
        if let Err(error) = self.webview.set_visible(!hidden) {
            log::debug!("WebView2 : visibilité non changée : {error}");
        }
        let level = if hidden {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        let core = self.webview.webview();
        // ICoreWebView2_19 : runtime WebView2 118 ou plus récent.
        // SAFETY : appel COM sur le thread de la WebView.
        let result = core
            .cast::<ICoreWebView2_19>()
            .and_then(|core| unsafe { core.SetMemoryUsageTargetLevel(level) });
        if let Err(error) = result {
            log::debug!("WebView2 : niveau de mémoire non changé : {error}");
        }
    }

    fn run_script(&self, script: String, callback: ScriptCallback) {
        // Le résultat arrive encodé en JSON : une chaîne est entre guillemets.
        // Appel COM direct : wry demande un rappel `Send`, inutile ici (le
        // résultat revient sur le thread de l'interface).
        //
        // Le rappel est appelé une seule fois : par WebView2 avec le
        // résultat, ou tout de suite avec `None` si `ExecuteScript` échoue
        // d'emblée (WebView fermée, par exemple) : jamais d'opération laissée
        // en attente.
        let slot = Rc::new(RefCell::new(Some(callback)));
        let pending = slot.clone();
        let core = self.webview.webview();
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
            let value = match (result, serde_json::from_str(&json)) {
                (Ok(()), Ok(serde_json::Value::String(text))) => Some(text),
                _ => None,
            };
            if let Some(callback) = pending.borrow_mut().take() {
                callback(value);
            }
            Ok(())
        }));
        // SAFETY : appel COM sur le thread de la WebView.
        if let Err(error) = unsafe { core.ExecuteScript(&HSTRING::from(script), &handler) } {
            log::debug!("WebView2 : script non exécuté : {error}");
            let callback = slot.borrow_mut().take();
            if let Some(callback) = callback {
                callback(None);
            }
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

    const DOCUMENT: COREWEBVIEW2_WEB_RESOURCE_CONTEXT = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT;

    /// Filtre de test : bloque tous les cadres et tout `ads.example`.
    fn shared(first: &str) -> Shared {
        let url = Url::parse(first).unwrap();
        Shared {
            hooks: Hooks {
                should_block: Rc::new(|url: &Url, _: Option<&Url>, kind| {
                    kind == ResourceKind::SubFrame || url.host_str() == Some("ads.example")
                }),
                clean_url: |url| {
                    url.query()
                        .is_some_and(|query| query.contains("utm_source"))
                        .then(|| {
                            let mut cleaned = url.clone();
                            cleaned.set_query(None);
                            cleaned
                        })
                },
                on_event: Rc::new(|_| {}),
            },
            page_url: RefCell::new(Some(url.clone())),
            pending_main: RefCell::new(Some(url)),
            reserved: RefCell::new(Vec::new()),
        }
    }

    #[test]
    fn iframe_de_la_meme_adresse_filtree() {
        let state = shared("https://site.example/page");
        // La page elle-même passe, une seule fois.
        assert_eq!(
            state.verdict("https://site.example/page", "GET", DOCUMENT),
            Verdict::Allow
        );
        // Une iframe de la même adresse est un cadre comme un autre.
        assert_eq!(
            state.verdict("https://site.example/page", "GET", DOCUMENT),
            Verdict::Block
        );
        // Navigation suivante de la page principale : à nouveau permise.
        assert!(state.navigation_starting(Url::parse("https://site.example/b").unwrap(), false));
        assert_eq!(
            state.verdict("https://site.example/b", "GET", DOCUMENT),
            Verdict::Allow
        );
    }

    #[test]
    fn fragment_ignore() {
        let state = shared("https://site.example/page#section");
        assert_eq!(
            state.verdict("https://site.example/page", "GET", DOCUMENT),
            Verdict::Allow
        );
    }

    #[test]
    fn nettoyage_en_get_seulement() {
        let state = shared("https://site.example/a?utm_source=x#haut");
        assert_eq!(
            state.verdict("https://site.example/a?utm_source=x", "GET", DOCUMENT),
            Verdict::Redirect(Url::parse("https://site.example/a#haut").unwrap())
        );
        // Formulaire envoyé en POST : laissé tel quel, corps compris.
        let state = shared("https://site.example/a?utm_source=x");
        assert_eq!(
            state.verdict("https://site.example/a?utm_source=x", "POST", DOCUMENT),
            Verdict::Allow
        );
    }

    #[test]
    fn redirection_nettoyee_avant_le_depart() {
        let state = shared("https://site.example/");
        assert!(!state.navigation_starting(
            Url::parse("https://site.example/b?utm_source=x").unwrap(),
            true
        ));
        // Sans paramètre de pistage, la redirection suit son cours.
        assert!(state.navigation_starting(Url::parse("https://site.example/c").unwrap(), true));
    }

    #[test]
    fn requetes_tierces_filtrees() {
        let state = shared("https://site.example/");
        assert_eq!(
            state.verdict(
                "https://ads.example/a.js",
                "GET",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT
            ),
            Verdict::Block
        );
        assert_eq!(
            state.verdict("data:text/html,x", "GET", DOCUMENT),
            Verdict::Allow
        );
    }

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

    #[test]
    fn permissions_refusees_par_defaut() {
        for kind in [
            COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION,
            COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS,
            COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ,
            COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS,
            COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS,
            COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES,
            COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT,
            COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS,
            COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION,
            COREWEBVIEW2_PERMISSION_KIND(999),
        ] {
            assert_eq!(permission_state(kind), COREWEBVIEW2_PERMISSION_STATE_DENY);
        }
        for kind in [
            COREWEBVIEW2_PERMISSION_KIND_CAMERA,
            COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
        ] {
            assert_eq!(
                permission_state(kind),
                COREWEBVIEW2_PERMISSION_STATE_DEFAULT
            );
        }
    }
}
