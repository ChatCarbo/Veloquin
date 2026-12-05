/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Téléchargements : `DownloadManager`, retéléchargement via `reqwest`,
//! reprise automatique avec l'en-tête HTTP `Range`, fichiers inachevés
//! effacés à la fermeture. Vide en P0, rempli en P3.
