/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Type des requêtes d'une page, commun aux deux moteurs (blocage pub).

/// Type de ressource demandée, dans le vocabulaire des listes EasyList
/// (`$script`, `$image`, `$third-party`…).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    /// Page principale de l'onglet : jamais bloquée.
    MainFrame,
    SubFrame,
    Script,
    Stylesheet,
    Image,
    Font,
    Media,
    Object,
    /// `fetch()`, `XMLHttpRequest`, `sendBeacon`.
    XmlHttpRequest,
    Ping,
    Other,
}
