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

impl ResourceKind {
    /// Depuis la `Destination` Fetch d'une requête Servo, telle que l'affiche
    /// son `Debug` (« Image », « Script »…). Servo 0.8 ne réexporte pas le type
    /// lui-même.
    pub fn from_destination(destination: &str, is_main_frame: bool) -> Self {
        match destination {
            "Document" if is_main_frame => Self::MainFrame,
            "Document" | "Frame" | "IFrame" => Self::SubFrame,
            "Script" | "Worker" | "SharedWorker" | "ServiceWorker" | "AudioWorklet"
            | "PaintWorklet" | "Xslt" => Self::Script,
            "Style" => Self::Stylesheet,
            "Image" => Self::Image,
            "Font" => Self::Font,
            "Audio" | "Video" | "Track" => Self::Media,
            "Object" | "Embed" => Self::Object,
            // `fetch()` et XHR n'ont pas de destination (chaîne vide).
            "None" | "Json" | "Text" => Self::XmlHttpRequest,
            "Report" => Self::Ping,
            _ => Self::Other,
        }
    }
}
