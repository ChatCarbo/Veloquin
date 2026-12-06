/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Nettoyage des paramètres de pistage dans les liens.
//!
//! Liste intégrée au binaire, volontairement prudente : seuls des paramètres
//! qui ne servent qu'à la mesure publicitaire, jamais au fonctionnement d'un
//! site. Les paramètres propres à un site (comme `si` sur YouTube) ne sont
//! pas retirés en v1.0.

use url::Url;

/// Préfixes : tout paramètre qui commence ainsi est retiré.
const PREFIXES: &[&str] = &["utm_", "pk_", "mtm_", "__hs"];

/// Noms exacts (comparés sans tenir compte de la casse).
const NAMES: &[&str] = &[
    // Google Ads, Analytics, DoubleClick
    "gclid",
    "gclsrc",
    "dclid",
    "gbraid",
    "wbraid",
    "_ga",
    "_gl",
    // Meta (Facebook, Instagram)
    "fbclid",
    "igshid",
    // Microsoft, Yandex, TikTok, Twitter/X, LinkedIn
    "msclkid",
    "yclid",
    "ttclid",
    "twclid",
    "li_fat_id",
    // Mailchimp, HubSpot, Marketo, Vero, Olytics, Openstat
    "mc_eid",
    "mc_cid",
    "_hsenc",
    "_hsmi",
    "hsctatracking",
    "mkt_tok",
    "vero_conv",
    "vero_id",
    "oly_anon_id",
    "oly_enc_id",
    "_openstat",
    // Divers
    "wickedid",
    "rb_clickid",
    "s_cid",
];

fn is_tracking(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    PREFIXES.iter().any(|prefix| lower.starts_with(prefix)) || NAMES.contains(&lower.as_str())
}

/// L'adresse sans ses paramètres de pistage, ou `None` s'il n'y avait rien
/// à retirer. L'ordre des autres paramètres et le fragment (`#…`) sont
/// gardés tels quels.
pub fn clean_url(url: &Url) -> Option<Url> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let query = url.query()?;
    let mut removed = false;
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let name = pair.split('=').next().unwrap_or_default();
            let tracking = !name.is_empty() && is_tracking(name);
            removed |= tracking;
            !tracking
        })
        .collect();
    if !removed {
        return None;
    }
    let mut cleaned = url.clone();
    let kept = kept.join("&");
    cleaned.set_query((!kept.is_empty()).then_some(kept.as_str()));
    Some(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(s: &str) -> Option<String> {
        clean_url(&Url::parse(s).unwrap()).map(|u| u.to_string())
    }

    #[test]
    fn retire_utm_et_fbclid() {
        assert_eq!(
            clean("https://ex.fr/a?utm_source=x&id=3&fbclid=abc&utm_campaign=y#haut"),
            Some("https://ex.fr/a?id=3#haut".into())
        );
    }

    #[test]
    fn retire_le_point_d_interrogation_si_vide() {
        assert_eq!(
            clean("https://ex.fr/a?gclid=1&UTM_Medium=2"),
            Some("https://ex.fr/a".into())
        );
    }

    #[test]
    fn rien_a_faire() {
        assert_eq!(clean("https://ex.fr/a?q=rust&page=2"), None);
        assert_eq!(clean("https://ex.fr/a"), None);
        assert_eq!(clean("file:///tmp/a.html?utm_source=x"), None);
    }

    #[test]
    fn garde_l_encodage_des_autres_parametres() {
        assert_eq!(
            clean("https://www.ecosia.org/search/?q=caf%C3%A9+cr%C3%A8me&msclkid=9"),
            Some("https://www.ecosia.org/search/?q=caf%C3%A9+cr%C3%A8me".into())
        );
    }

    #[test]
    fn ne_touche_pas_aux_parametres_proches() {
        // « utm » seul ou « gclid_x » ne sont pas des paramètres connus.
        assert_eq!(clean("https://ex.fr/?utm=1&gclid_x=2"), None);
    }
}
