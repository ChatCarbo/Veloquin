/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Cœur de Veloquin : logique indépendante de la plateforme et de Servo.
//!
//! Résolution de la saisie (adresse ou recherche), favoris et recherche
//! approximative, couche « moteur » commune à Servo et à la WebView de
//! secours. La WebView fantôme vit dans crates/app (ghost.rs) : elle a
//! besoin de Servo.

pub mod address;
pub mod bookmarks;
pub mod engine;
pub mod fuzzy;
pub mod redirect;
pub mod resource;
pub mod zoom;

pub use address::{HOME_URL, http_fallback, https_was_guessed, resolve};
pub use bookmarks::{Bookmark, BookmarkError, Bookmarks, Suggestion};
pub use engine::{Engine, EngineKind, ScriptCallback};
pub use redirect::{js_string, redirect_page};
pub use resource::ResourceKind;
pub use zoom::{zoom_in, zoom_out, zoom_percent};
