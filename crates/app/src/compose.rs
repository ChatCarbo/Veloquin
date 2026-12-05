/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Composition de la fenêtre : la page Servo en bas, l'image de l'interface
//! Slint en haut. Deux simples copies de framebuffer (`glBlitFramebuffer`),
//! sans shader ni second contexte GPU.

use glow::HasContext;
use servo::{OffscreenRenderingContext, RenderingContext, WindowRenderingContext};

/// Texture qui reçoit les pixels de l'interface, attachée à un framebuffer
/// pour pouvoir la copier dans la fenêtre.
pub struct UiTexture {
    texture: glow::Texture,
    framebuffer: glow::Framebuffer,
    width: u32,
    height: u32,
}

impl UiTexture {
    fn new(gl: &glow::Context, width: u32, height: u32) -> Option<Self> {
        // SAFETY : appels OpenGL sur le contexte courant de la fenêtre.
        unsafe {
            let texture = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            let framebuffer = gl.create_framebuffer().ok()?;
            let previous = current_framebuffer(gl, glow::READ_FRAMEBUFFER_BINDING);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
            gl.framebuffer_texture_2d(
                glow::READ_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            let complete =
                gl.check_framebuffer_status(glow::READ_FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, previous);
            gl.bind_texture(glow::TEXTURE_2D, None);
            if !complete {
                log::error!("framebuffer de l'interface incomplet");
                gl.delete_framebuffer(framebuffer);
                gl.delete_texture(texture);
                return None;
            }
            Some(Self {
                texture,
                framebuffer,
                width,
                height,
            })
        }
    }

    fn delete(self, gl: &glow::Context) {
        // SAFETY : objets créés sur ce contexte.
        unsafe {
            gl.delete_framebuffer(self.framebuffer);
            gl.delete_texture(self.texture);
        }
    }

    fn upload(&self, gl: &glow::Context, rgba: &[u8]) {
        debug_assert_eq!(rgba.len(), (self.width * self.height * 4) as usize);
        // SAFETY : la taille des données correspond à la texture.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                self.width as i32,
                self.height as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(rgba)),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }
}

/// Compose la fenêtre et l'affiche.
pub struct Compositor {
    ui_texture: Option<UiTexture>,
}

impl Compositor {
    pub fn new() -> Self {
        Self { ui_texture: None }
    }

    /// Remplace l'image de l'interface (`width` × `height`, RGBA, lignes de
    /// haut en bas).
    pub fn update_ui(&mut self, gl: &glow::Context, width: u32, height: u32, rgba: &[u8]) {
        let reusable = self
            .ui_texture
            .as_ref()
            .is_some_and(|t| t.width == width && t.height == height);
        if !reusable {
            if let Some(old) = self.ui_texture.take() {
                old.delete(gl);
            }
            self.ui_texture = UiTexture::new(gl, width, height);
        }
        if let Some(texture) = &self.ui_texture {
            texture.upload(gl, rgba);
        }
    }

    /// Copie la page sous la rangée du haut, puis l'interface par-dessus.
    /// `toolbar` est la hauteur de la rangée en pixels physiques.
    pub fn compose(
        &self,
        window: &WindowRenderingContext,
        page: &OffscreenRenderingContext,
        toolbar: u32,
    ) {
        let gl = window.glow_gl_api();
        let size = window.size();
        let (width, height) = (size.width as i32, size.height as i32);
        let page_height = (height - toolbar as i32).max(0);

        // Lier d'abord le framebuffer de la fenêtre : la copie de Servo
        // efface la zone cible avant de lier sa cible, elle effacerait sinon
        // la page elle-même (encore liée après `WebView::paint`).
        window.prepare_for_rendering();
        // SAFETY : appel OpenGL sur le contexte courant de la fenêtre.
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
        }
        // Repère OpenGL : origine en bas à gauche. La page occupe le bas.
        match page.render_to_parent_callback() {
            Some(blit) => blit(
                &gl,
                euclid::default::Rect::new(
                    euclid::default::Point2D::origin(),
                    euclid::default::Size2D::new(width, page_height),
                ),
            ),
            None => unsafe {
                // Pas encore de première image : fond sombre.
                gl.clear_color(0.047, 0.051, 0.059, 1.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
            },
        }

        if let Some(ui) = &self.ui_texture {
            // SAFETY : copie depuis le framebuffer de l'interface vers celui
            // de la fenêtre, déjà lié par la copie de la page.
            unsafe {
                let target = current_framebuffer(&gl, glow::DRAW_FRAMEBUFFER_BINDING);
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(ui.framebuffer));
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, target);
                // Retournement vertical : la ligne 0 de l'image est le haut.
                let ui_height = (ui.height as i32).min(height);
                gl.blit_framebuffer(
                    0,
                    0,
                    ui.width as i32,
                    ui_height,
                    0,
                    height,
                    ui.width as i32,
                    height - ui_height,
                    glow::COLOR_BUFFER_BIT,
                    glow::NEAREST,
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, target);
            }
        }
        window.present();
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        if let Some(texture) = self.ui_texture.take() {
            texture.delete(gl);
        }
    }
}

/// Framebuffer lié actuellement (`None` = framebuffer par défaut).
unsafe fn current_framebuffer(gl: &glow::Context, binding: u32) -> Option<glow::Framebuffer> {
    // SAFETY : simple lecture d'état OpenGL.
    let id = unsafe { gl.get_parameter_i32(binding) } as u32;
    std::num::NonZeroU32::new(id).map(glow::NativeFramebuffer)
}
