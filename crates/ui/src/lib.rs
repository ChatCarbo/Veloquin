/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Interface de Veloquin (Slint) : logo, numéro de version, Précédent,
//! barre unique adresse + recherche avec étoile, Recharger.
//!
//! Veloquin garde sa propre fenêtre winit. Slint dessine la rangée du haut
//! en logiciel dans un petit tampon de pixels (`UiLayer`), que l'application
//! copie par-dessus le rendu Servo. Pas de second contexte GPU : c'est le
//! risque principal de P1 dans la roadmap, évité ainsi.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{LogicalPosition, PhysicalSize};

slint::include_modules!();

pub use slint::platform::{Key, PointerEventButton};
pub use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

/// Langue de l'interface : celle de l'OS, français si elle commence par
/// « fr », anglais sinon. Aucun réglage, donc rien à conserver.
pub fn language_for(os_locale: Option<&str>) -> &'static str {
    match os_locale {
        Some(locale) if locale.to_ascii_lowercase().starts_with("fr") => "fr",
        _ => "en",
    }
}

/// Police de l'interface : celle du système (charte graphique), aucune
/// police embarquée. Segoe UI sous Windows ; ailleurs, la police par défaut
/// de Slint (portages Linux et Android à venir).
pub fn system_font_family() -> &'static str {
    if cfg!(windows) { "Segoe UI" } else { "" }
}

/// La rangée du haut, dessinée par Slint dans un tampon RGB.
pub struct UiLayer {
    window: Rc<MinimalSoftwareWindow>,
    pub ui: VeloquinUi,
    pixels: RefCell<Vec<PremultipliedRgbaColor>>,
    size: std::cell::Cell<PhysicalSize>,
    /// La barre avait le clavier quand la fenêtre l'a perdu.
    bar_was_focused: std::cell::Cell<bool>,
}

impl UiLayer {
    /// Installe la plateforme Slint de Veloquin et crée l'interface dans la
    /// langue donnée (« fr » ou « en »). À n'appeler qu'une fois par
    /// processus.
    pub fn new(language: &str) -> Result<Self, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        slint::platform::set_platform(Box::new(VeloquinPlatform {
            window: window.clone(),
            start: Instant::now(),
            clipboard: RefCell::new(None),
        }))
        .map_err(|error| slint::PlatformError::Other(error.to_string()))?;
        let ui = VeloquinUi::new()?;
        ui.set_font_family(system_font_family().into());
        // Les traductions intégrées ne sont connues de Slint qu'une fois
        // l'interface créée. Les chaînes source sont en anglais.
        if let Err(error) = slint::select_bundled_translation(language) {
            eprintln!("Veloquin : langue « {language} » indisponible : {error}");
        }
        ui.show()?;
        Ok(Self {
            window,
            ui,
            pixels: RefCell::new(Vec::new()),
            size: std::cell::Cell::new(PhysicalSize::new(0, 0)),
            bar_was_focused: std::cell::Cell::new(false),
        })
    }

    pub fn scale_factor(&self) -> f32 {
        self.window.scale_factor()
    }

    pub fn set_scale_factor(&self, scale_factor: f32) {
        self.window
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
    }

    /// Hauteur de la rangée seule, en pixels physiques.
    pub fn toolbar_height(&self) -> u32 {
        (self.ui.get_toolbar_height() * self.scale_factor()).ceil() as u32
    }

    /// Hauteur occupée par l'interface (rangée + suggestions ouvertes), en
    /// pixels physiques.
    pub fn wanted_height(&self) -> u32 {
        (self.ui.get_wanted_height() * self.scale_factor()).ceil() as u32
    }

    /// Ajuste la surface de Slint à la largeur de la fenêtre et à la hauteur
    /// voulue par l'interface. Retourne `true` si la taille a changé.
    pub fn fit(&self, window_width: u32, window_height: u32) -> bool {
        let height = self.wanted_height().min(window_height).max(1);
        let size = PhysicalSize::new(window_width.max(1), height);
        if self.size.get() == size {
            return false;
        }
        self.size.set(size);
        self.window.set_size(size);
        true
    }

    pub fn size(&self) -> PhysicalSize {
        self.size.get()
    }

    /// Le point (en pixels physiques de la fenêtre) est-il sur l'interface ?
    pub fn contains(&self, y: f64) -> bool {
        y >= 0.0 && y < self.size.get().height as f64
    }

    /// Dessine l'interface si quelque chose a changé. Retourne alors les
    /// pixels RGBA (lignes de haut en bas, `size().width` pixels par ligne).
    pub fn render(&self) -> Option<std::cell::Ref<'_, [u8]>> {
        slint::platform::update_timers_and_animations();
        let size = self.size.get();
        let len = size.width as usize * size.height as usize;
        let drawn = self.window.draw_if_needed(|renderer| {
            let mut pixels = self.pixels.borrow_mut();
            if pixels.len() != len {
                pixels.clear();
                pixels.resize(len, PremultipliedRgbaColor::default());
                pixels.shrink_to_fit();
            }
            renderer.render(&mut pixels, size.width as usize);
        });
        drawn.then(|| std::cell::Ref::map(self.pixels.borrow(), |p| bytemuck::cast_slice(p)))
    }

    /// Faut-il redessiner bientôt (animation, curseur qui clignote) ?
    pub fn next_wakeup(&self) -> Option<Duration> {
        if self.window.has_active_animations() {
            return Some(Duration::from_millis(16));
        }
        slint::platform::duration_until_next_timer_update()
    }

    /// La fenêtre gagne ou perd le clavier (Alt+Tab, clic ailleurs). Fenêtre
    /// inactive, le curseur de la barre ne clignote plus : plus aucun
    /// réveil deux fois par seconde pour le redessiner (phase P4). La barre
    /// retrouve le clavier au retour, sans changer la sélection.
    pub fn set_active(&self, active: bool) {
        if active {
            self.ui.set_keep_selection(self.bar_was_focused.get());
        } else {
            self.bar_was_focused.set(self.ui.get_bar_focused());
        }
        self.window
            .dispatch_event(WindowEvent::WindowActiveChanged(active));
        if active && !self.ui.get_bar_focused() {
            // La barre a été quittée entre-temps (clic dans la page) : le
            // prochain clic dans la barre resélectionne tout, comme d'habitude.
            self.ui.set_keep_selection(false);
        }
    }

    pub fn pointer_moved(&self, x: f64, y: f64) {
        let position = self.logical(x, y);
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position });
    }

    pub fn pointer_button(&self, x: f64, y: f64, button: PointerEventButton, pressed: bool) {
        let position = self.logical(x, y);
        self.window.dispatch_event(if pressed {
            WindowEvent::PointerPressed { position, button }
        } else {
            WindowEvent::PointerReleased { position, button }
        });
    }

    pub fn pointer_scrolled(&self, x: f64, y: f64, delta_x: f32, delta_y: f32) {
        let position = self.logical(x, y);
        self.window.dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x,
            delta_y,
        });
    }

    pub fn pointer_exited(&self) {
        self.window.dispatch_event(WindowEvent::PointerExited);
    }

    /// Touche pressée, relâchée ou répétée. `text` est le caractère, ou un
    /// `Key` converti en chaîne pour les touches spéciales.
    pub fn key(&self, text: SharedString, pressed: bool, repeat: bool) {
        self.window.dispatch_event(match (pressed, repeat) {
            (true, false) => WindowEvent::KeyPressed { text },
            (true, true) => WindowEvent::KeyPressRepeated { text },
            (false, _) => WindowEvent::KeyReleased { text },
        });
    }

    fn logical(&self, x: f64, y: f64) -> LogicalPosition {
        let scale = self.scale_factor();
        LogicalPosition::new(x as f32 / scale, y as f32 / scale)
    }
}

struct VeloquinPlatform {
    window: Rc<MinimalSoftwareWindow>,
    start: Instant,
    /// Ouvert à la première utilisation du presse-papiers seulement.
    clipboard: RefCell<Option<arboard::Clipboard>>,
}

impl VeloquinPlatform {
    fn with_clipboard<T>(&self, f: impl FnOnce(&mut arboard::Clipboard) -> Option<T>) -> Option<T> {
        let mut clipboard = self.clipboard.borrow_mut();
        if clipboard.is_none() {
            *clipboard = arboard::Clipboard::new().ok();
        }
        clipboard.as_mut().and_then(f)
    }
}

impl Platform for VeloquinPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.start.elapsed()
    }

    fn set_clipboard_text(&self, text: &str, clipboard: slint::platform::Clipboard) {
        if clipboard == slint::platform::Clipboard::DefaultClipboard {
            self.with_clipboard(|c| c.set_text(text).ok());
        }
    }

    fn clipboard_text(&self, clipboard: slint::platform::Clipboard) -> Option<String> {
        if clipboard != slint::platform::Clipboard::DefaultClipboard {
            return None;
        }
        self.with_clipboard(|c| c.get_text().ok())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    /// Chaque chaîne @tr() de l'interface doit avoir sa traduction
    /// française (spec, « Langues » : la CI échoue sinon).
    #[test]
    fn toutes_les_chaines_sont_traduites() {
        let slint = include_str!("../ui/veloquin.slint");
        let po = include_str!("../lang/fr/LC_MESSAGES/veloquin-ui.po");

        let source: BTreeSet<&str> = slint
            .split("@tr(\"")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect();
        assert!(!source.is_empty());

        let mut translated = BTreeSet::new();
        let mut lines = po.lines().peekable();
        while let Some(line) = lines.next() {
            if let Some(id) = line
                .strip_prefix("msgid \"")
                .and_then(|l| l.strip_suffix('"'))
            {
                let text = lines
                    .peek()
                    .and_then(|l| l.strip_prefix("msgstr \""))
                    .and_then(|l| l.strip_suffix('"'))
                    .unwrap_or_default();
                if !id.is_empty() && !text.is_empty() {
                    translated.insert(id);
                }
            }
        }
        let missing: Vec<_> = source.difference(&translated).collect();
        assert!(
            missing.is_empty(),
            "chaînes sans traduction française : {missing:?}"
        );
    }

    #[test]
    fn langue() {
        assert_eq!(super::language_for(Some("fr-FR")), "fr");
        assert_eq!(super::language_for(Some("FR_ca")), "fr");
        assert_eq!(super::language_for(Some("en-US")), "en");
        assert_eq!(super::language_for(Some("de-DE")), "en");
        assert_eq!(super::language_for(None), "en");
    }

    #[test]
    fn francais_integre_au_binaire() {
        let layer = super::UiLayer::new("fr").unwrap();
        assert!(slint::select_bundled_translation("fr").is_ok());
        layer.fit(800, 600);
        assert_eq!(layer.size().height, 48);
        assert!(layer.render().is_some());
    }
}
