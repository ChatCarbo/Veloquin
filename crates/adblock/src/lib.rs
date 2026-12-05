/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Blocage pub et anti-pistage : `AdBlocker` (crate `adblock` de Brave,
//! listes EasyList et EasyPrivacy) branché sur
//! `WebViewDelegate::load_web_resource`, nettoyage des paramètres de pistage
//! des liens. Vide en P0, rempli en P2.
