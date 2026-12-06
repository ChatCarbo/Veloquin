/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Blocage pub et anti-pistage (phase P2).
//!
//! - [`AdBlocker`] : moteur de la crate `adblock` de Brave, chargé avec
//!   EasyList et EasyPrivacy, interrogé pour chaque requête depuis
//!   `WebViewDelegate::load_web_resource`. Il donne aussi les sélecteurs CSS
//!   des filtres cosmétiques (masquage des emplacements de pub).
//! - [`lists`] : listes de filtres téléchargées au premier lancement, puis
//!   mises à jour en arrière-plan, et moteur compilé gardé sur disque pour
//!   un démarrage rapide (données publiques, exception à la règle « aucune
//!   trace »).
//! - [`clean_url`] : retire des liens les paramètres de pistage (`utm_*`,
//!   `fbclid`, `gclid`…).

pub mod cosmetic;
pub mod lists;
mod tracking;

use std::collections::HashSet;

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use url::Url;

pub use tracking::clean_url;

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

    fn as_adblock(self) -> &'static str {
        match self {
            Self::MainFrame => "document",
            Self::SubFrame => "sub_frame",
            Self::Script => "script",
            Self::Stylesheet => "stylesheet",
            Self::Image => "image",
            Self::Font => "font",
            Self::Media => "media",
            Self::Object => "object",
            Self::XmlHttpRequest => "xmlhttprequest",
            Self::Ping => "ping",
            Self::Other => "other",
        }
    }
}

/// Moteur de blocage prêt à l'emploi.
pub struct AdBlocker {
    engine: Engine,
}

impl AdBlocker {
    /// Compile des listes au format EasyList. Compter une à deux secondes
    /// pour EasyList + EasyPrivacy : à faire hors du thread principal.
    pub fn compile<'a>(lists: impl IntoIterator<Item = &'a str>) -> Self {
        let mut set = FilterSet::new(false);
        for list in lists {
            set.add_filter_list(list.to_owned(), ParseOptions::default());
        }
        Self {
            engine: Engine::new_with_filter_set(set),
        }
    }

    /// Recharge un moteur produit par [`AdBlocker::serialize`]. Rapide
    /// (quelques dizaines de millisecondes) : fait au démarrage.
    pub fn deserialize(bytes: &[u8]) -> Option<Self> {
        let mut engine = Engine::default();
        match engine.deserialize(bytes) {
            Ok(()) => Some(Self { engine }),
            Err(error) => {
                log::warn!("moteur de filtres illisible : {error:?}");
                None
            }
        }
    }

    pub fn serialize(&self) -> Vec<u8> {
        self.engine.serialize()
    }

    /// Faut-il bloquer cette requête ?
    ///
    /// `page` est l'adresse du document qui fait la requête (le référent, à
    /// défaut la page de l'onglet). Règles de la spec : la page principale
    /// n'est jamais bloquée, et une requête de même origine que la page ne
    /// l'est pas non plus (« première partie »), sauf règle `$important`,
    /// qui est explicite.
    pub fn should_block(&self, url: &Url, page: Option<&Url>, kind: ResourceKind) -> bool {
        if kind == ResourceKind::MainFrame || !matches!(url.scheme(), "http" | "https") {
            return false;
        }
        let source = page.map_or("", Url::as_str);
        let Ok(request) = Request::new(url.as_str(), source, kind.as_adblock(), "get") else {
            return false;
        };
        let result = self.engine.check_network_request(&request);
        if !result.should_block() {
            return false;
        }
        let same_origin = page.is_some_and(|page| page.origin() == url.origin());
        !same_origin || result.important
    }

    /// Filtres cosmétiques propres à une page : sélecteurs à masquer pour ce
    /// site, et de quoi calculer les sélecteurs génériques.
    pub fn page_cosmetics(&self, page: &Url) -> PageCosmetics {
        if !matches!(page.scheme(), "http" | "https") {
            return PageCosmetics::default();
        }
        let resources = self.engine.url_cosmetic_resources(page.as_str());
        let mut hide: Vec<String> = resources.hide_selectors.into_iter().collect();
        hide.sort();
        PageCosmetics {
            hide_selectors: hide,
            generic_allowed: !resources.generichide,
            exceptions: resources.exceptions,
        }
    }

    /// Sélecteurs génériques (`##.pub`, `###banniere`) qui visent des classes
    /// ou des identifiants présents dans la page.
    pub fn generic_selectors(
        &self,
        classes: &[String],
        ids: &[String],
        page: &PageCosmetics,
    ) -> Vec<String> {
        if !page.generic_allowed {
            return Vec::new();
        }
        self.engine
            .hidden_class_id_selectors(classes, ids, &page.exceptions)
    }
}

/// Filtres cosmétiques d'une page (voir [`AdBlocker::page_cosmetics`]).
#[derive(Debug, Default, Clone)]
pub struct PageCosmetics {
    /// Sélecteurs à masquer tout de suite.
    pub hide_selectors: Vec<String>,
    /// `false` si une règle `$generichide` couvre la page.
    pub generic_allowed: bool,
    exceptions: HashSet<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "\
||ads.example^
||tracker.example^$third-party
/banner/ad-
##.pub-banniere
example.org##.encart
||important.example^$important
||first.example/stats.js
";

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn bloque_un_domaine_de_pub() {
        let blocker = AdBlocker::compile([LIST]);
        let page = url("https://news.example.com/article");
        assert!(blocker.should_block(
            &url("https://ads.example/x.js"),
            Some(&page),
            ResourceKind::Script
        ));
        assert!(!blocker.should_block(
            &url("https://cdn.example.com/app.js"),
            Some(&page),
            ResourceKind::Script
        ));
    }

    #[test]
    fn ne_bloque_jamais_la_page_principale() {
        let blocker = AdBlocker::compile([LIST]);
        assert!(!blocker.should_block(&url("https://ads.example/"), None, ResourceKind::MainFrame));
    }

    #[test]
    fn premiere_partie_epargnee_sauf_important() {
        let blocker = AdBlocker::compile([LIST]);
        let page = url("https://first.example/");
        assert!(!blocker.should_block(
            &url("https://first.example/stats.js"),
            Some(&page),
            ResourceKind::Script
        ));
        let page = url("https://important.example/");
        assert!(blocker.should_block(
            &url("https://important.example/x.js"),
            Some(&page),
            ResourceKind::Script
        ));
    }

    #[test]
    fn option_third_party_respectee() {
        let blocker = AdBlocker::compile([LIST]);
        let other = url("https://site.example.net/");
        assert!(blocker.should_block(
            &url("https://tracker.example/p.gif"),
            Some(&other),
            ResourceKind::Image
        ));
    }

    #[test]
    fn serialisation_aller_retour() {
        let blocker = AdBlocker::compile([LIST]);
        let bytes = blocker.serialize();
        let reloaded = AdBlocker::deserialize(&bytes).expect("relisible");
        let page = url("https://news.example.com/");
        assert!(reloaded.should_block(
            &url("https://ads.example/x.js"),
            Some(&page),
            ResourceKind::Script
        ));
        assert!(AdBlocker::deserialize(b"pas un moteur").is_none());
    }

    #[test]
    fn filtres_cosmetiques() {
        let blocker = AdBlocker::compile([LIST]);
        let page = blocker.page_cosmetics(&url("https://example.org/"));
        assert!(page.hide_selectors.contains(&".encart".to_owned()));
        let generic =
            blocker.generic_selectors(&["pub-banniere".to_owned(), "texte".to_owned()], &[], &page);
        assert_eq!(generic, vec![".pub-banniere".to_owned()]);
        let ailleurs = blocker.page_cosmetics(&url("https://autre.example/"));
        assert!(ailleurs.hide_selectors.is_empty());
    }

    #[test]
    fn destinations_servo() {
        assert_eq!(
            ResourceKind::from_destination("Document", true),
            ResourceKind::MainFrame
        );
        assert_eq!(
            ResourceKind::from_destination("Document", false),
            ResourceKind::SubFrame
        );
        assert_eq!(
            ResourceKind::from_destination("None", false),
            ResourceKind::XmlHttpRequest
        );
        assert_eq!(
            ResourceKind::from_destination("Style", false),
            ResourceKind::Stylesheet
        );
    }
}
