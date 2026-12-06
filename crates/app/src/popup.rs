/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Suggestions de la barre en mode secours.
//!
//! La WebView du système est une fenêtre native posée sous la rangée :
//! l'image de l'interface, composée sous elle, ne peut pas la recouvrir.
//! Les suggestions s'affichent donc dans une petite fenêtre à part, sans
//! bord, rattachée à la fenêtre principale et posée juste sous la rangée.
//! Elle montre la même image Slint (la partie sous la rangée), copiée en
//! logiciel par softbuffer : ni contexte GPU, ni second composant Slint.

use std::num::NonZeroU32;
use std::rc::Rc;

use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowId};

pub struct SuggestionPopup {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    /// Dernière image, gardée pour la redessiner à la demande du système.
    frame: Vec<u32>,
    size: PhysicalSize<u32>,
    /// Haut de la fenêtre, en pixels physiques sous le haut de la fenêtre
    /// principale : la hauteur de la rangée.
    pub top: u32,
    visible: bool,
}

impl SuggestionPopup {
    pub fn new(event_loop: &ActiveEventLoop, owner: &Window) -> Result<Self, String> {
        let window = event_loop
            .create_window(veloquin_webview::popup_attributes(owner))
            .map_err(|error| format!("fenêtre des suggestions : {error}"))?;
        let window = Rc::new(window);
        let context = softbuffer::Context::new(window.clone())
            .map_err(|error| format!("softbuffer : {error}"))?;
        let surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|error| format!("softbuffer : {error}"))?;
        Ok(Self {
            window,
            surface,
            frame: Vec::new(),
            size: PhysicalSize::new(0, 0),
            top: 0,
            visible: false,
        })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Montre les lignes `top..height` de l'image de l'interface (`rgba`,
    /// `width` × `height`, alpha prémultiplié), sous la rangée de `owner`.
    /// Cache la fenêtre s'il n'y a rien sous la rangée.
    pub fn show(&mut self, owner: &Window, rgba: &[u8], width: u32, height: u32, top: u32) {
        if height <= top || width == 0 {
            self.hide();
            return;
        }
        let size = PhysicalSize::new(width, height - top);
        let start = (top * width * 4) as usize;
        self.frame.clear();
        self.frame.extend(rgba[start..].chunks_exact(4).map(|p| {
            // Fond opaque : l'alpha prémultiplié ne change rien ici.
            (u32::from(p[0]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[2])
        }));
        self.top = top;
        if self.size != size {
            self.size = size;
            let _ = self.window.request_inner_size(size);
        }
        self.place(owner);
        self.present();
        if !self.visible {
            self.visible = true;
            veloquin_webview::show_popup(&self.window, true);
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            veloquin_webview::show_popup(&self.window, false);
        }
    }

    /// Suit la fenêtre principale (déplacée, redimensionnée).
    pub fn place(&self, owner: &Window) {
        if let Ok(origin) = owner.inner_position() {
            self.window
                .set_outer_position(PhysicalPosition::new(origin.x, origin.y + self.top as i32));
        }
    }

    /// Redessine la dernière image (le système l'a demandé).
    pub fn present(&mut self) {
        let (Some(width), Some(height)) = (
            NonZeroU32::new(self.size.width),
            NonZeroU32::new(self.size.height),
        ) else {
            return;
        };
        if self.frame.len() != (self.size.width * self.size.height) as usize {
            return;
        }
        if let Err(error) = self.surface.resize(width, height) {
            log::debug!("suggestions : {error}");
            return;
        }
        match self.surface.buffer_mut() {
            Ok(mut buffer) => {
                buffer.copy_from_slice(&self.frame);
                if let Err(error) = buffer.present() {
                    log::debug!("suggestions : {error}");
                }
            }
            Err(error) => log::debug!("suggestions : {error}"),
        }
    }
}
