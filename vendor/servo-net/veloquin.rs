/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Veloquin : réglages de confidentialité ajoutés à servo-net 0.8.0.
//!
//! Ce module n'existe pas dans Servo. Il est appelé à trois endroits de
//! `http_loader.rs`, chacun marqué d'un commentaire « Veloquin : ». Voir
//! `vendor/README.md` pour la liste complète des changements.
//!
//! - **Cookies tiers bloqués** : une requête vers un autre site que celui de
//!   la page (au sens du « site » HTML : schéma ignoré, domaine enregistrable)
//!   part sans cookies ni identifiants, et ses `Set-Cookie` sont ignorés.
//! - **Referer** : jamais envoyé hors de l'origine de la page.
//! - **Redirections** : un filtre posé par Veloquin peut réécrire l'adresse
//!   d'une redirection HTTP (nettoyage des paramètres de pistage).

use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

use net_traits::pub_domains::Site;
use net_traits::request::{Destination, Request};
use parking_lot::RwLock;
use servo_base::id::WebViewId;
use servo_url::{Host, ImmutableOrigin, ServoUrl};
use url::Url;

/// Site (domaine enregistrable) de la page de premier niveau de chaque
/// WebView, noté à chaque navigation de premier niveau. Sert quand la
/// requête ne porte pas sa « clé de partition réseau » : navigation d'un
/// iframe, requêtes des workers.
static TOP_LEVEL_SITES: LazyLock<RwLock<HashMap<WebViewId, Host>>> =
    LazyLock::new(Default::default);

/// Au-delà, la table est vidée : quelques WebView vivent en même temps
/// (page, fantôme des téléchargements, WebView auxiliaire de `window.open`),
/// mais le fantôme en crée un nouveau à chaque tâche.
const MAX_WEBVIEWS: usize = 64;

/// Filtre des adresses de redirection, posé une fois par l'application.
static REDIRECT_FILTER: OnceLock<fn(&Url) -> Option<Url>> = OnceLock::new();

/// Pose le filtre appliqué à chaque adresse de redirection HTTP. Il renvoie
/// l'adresse à suivre à la place, ou `None` pour garder celle du serveur.
/// Seul le premier appel compte.
pub fn set_redirect_filter(filter: fn(&Url) -> Option<Url>) {
    let _ = REDIRECT_FILTER.set(filter);
}

/// L'adresse de redirection après le filtre de Veloquin.
pub(crate) fn filter_redirect(location: ServoUrl) -> ServoUrl {
    match REDIRECT_FILTER.get().and_then(|filter| filter(location.as_url())) {
        Some(cleaned) if matches!(cleaned.scheme(), "http" | "https") => {
            ServoUrl::from_url(cleaned)
        },
        _ => location,
    }
}

/// Hôte du site d'une origine : domaine enregistrable (`www.example.co.uk`
/// → `example.co.uk`), ou l'hôte tel quel pour une adresse IP. `None` pour
/// une origine opaque (`data:`, `file:`, bac à sable…).
fn site_host(origin: &ImmutableOrigin) -> Option<Host> {
    match Site::from_origin(origin) {
        Site::Tuple { host, .. } => Some(host),
        Site::Opaque(_) => None,
    }
}

/// Une navigation de premier niveau : la page elle-même, pas un iframe.
fn is_top_level_navigation(request: &Request) -> bool {
    request.destination == Destination::Document &&
        !request
            .client
            .as_ref()
            .is_some_and(|client| client.is_nested_browsing_context)
}

/// Vrai si la requête vise un autre site que la page de premier niveau.
/// Dans le doute (site de la page inconnu ou opaque), la requête est
/// considérée comme de premier niveau : on ne casse rien.
///
/// Une navigation de premier niveau n'est jamais tierce : elle note au
/// passage le site de la nouvelle page, à chaque étape d'une redirection.
pub(crate) fn is_third_party(request: &Request) -> bool {
    let target = site_host(&request.current_url().origin());

    if is_top_level_navigation(request) {
        if let Some(webview_id) = request.target_webview_id {
            let mut sites = TOP_LEVEL_SITES.write();
            if sites.len() >= MAX_WEBVIEWS && !sites.contains_key(&webview_id) {
                sites.clear();
            }
            match target {
                Some(site) => sites.insert(webview_id, site),
                None => sites.remove(&webview_id),
            };
        }
        return false;
    }

    let Some(target) = target else {
        return false;
    };
    let top_level = match request
        .client
        .as_ref()
        .and_then(|client| client.network_partition_key.as_ref())
    {
        Some(Site::Tuple { host, .. }) => Some(host.clone()),
        Some(Site::Opaque(_)) => None,
        None => request
            .target_webview_id
            .and_then(|webview_id| TOP_LEVEL_SITES.read().get(&webview_id).cloned()),
    };
    top_level.is_some_and(|top_level| top_level != target)
}

/// Le Referer ne quitte jamais l'origine de la page : `false` dès que la
/// requête vise une autre origine, quelle que soit la politique de la page.
pub(crate) fn referrer_allowed(referrer_source: &ServoUrl, current_url: &ServoUrl) -> bool {
    referrer_source.origin() == current_url.origin()
}
