/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Couche plateforme de Veloquin.
//!
//! Tout ce qui touche au système de fenêtrage (winit) et à la traduction
//! des événements natifs vers Servo vit ici, pour que le portage Linux puis
//! Android reste cantonné à ce crate.

pub mod crash_dialog;
pub mod cursor;
pub mod input;
pub mod waker;
pub mod window_style;

pub use waker::{Waker, WakerEvent};
