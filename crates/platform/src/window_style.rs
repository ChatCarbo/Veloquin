/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Fenêtre sans barre de titre aux coins arrondis.
//!
//! Sous Windows 11, le gestionnaire de fenêtres (DWM) arrondit les coins
//! sur demande. Windows 10 ignore la demande : coins droits. Linux et
//! Android viendront avec leurs portages.

use winit::window::{Window, WindowAttributes};

/// Identifiant de l'icône embarquée dans `veloquin.exe` (crates/app/build.rs).
pub const APP_ICON_ID: u16 = 1;

/// Icône Veloquin pour la fenêtre et la barre des tâches. Sous Windows, elle
/// est relue depuis les ressources de l'exécutable ; ailleurs, rien pour
/// l'instant (portage Linux).
pub fn with_app_icon(attributes: WindowAttributes) -> WindowAttributes {
    #[cfg(windows)]
    {
        use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
        use winit::window::Icon;
        match Icon::from_resource(APP_ICON_ID, None) {
            Ok(icon) => attributes
                .with_window_icon(Some(icon.clone()))
                .with_taskbar_icon(Some(icon)),
            Err(error) => {
                log::warn!("icône de l'application introuvable : {error}");
                attributes
            }
        }
    }
    #[cfg(not(windows))]
    attributes
}

/// Demande des coins arrondis au système, quand il sait le faire.
pub fn round_corners(window: &Window) {
    #[cfg(windows)]
    windows::round_corners(window);
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    pub(super) fn round_corners(window: &Window) {
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get() as HWND;
        let preference = DWMWCP_ROUND;
        // SAFETY : `hwnd` est la fenêtre vivante de winit, et la valeur
        // passée a bien la taille annoncée.
        let result = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&raw const preference).cast(),
                size_of_val(&preference) as u32,
            )
        };
        if result != 0 {
            log::debug!("coins arrondis refusés par DWM (Windows 10 ?) : {result:#x}");
        }
    }
}
