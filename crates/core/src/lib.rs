/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Cœur de Veloquin : logique indépendante de la plateforme et de Servo.
//!
//! En P0, seulement la résolution de ce que l'utilisateur tape (adresse ou
//! recherche). `TabManager`, `GhostWebView` et le cycle de vie arrivent en
//! P1 et P3.

pub mod address;

pub use address::{HOME_URL, resolve};
