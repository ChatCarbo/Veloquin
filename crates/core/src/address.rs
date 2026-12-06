/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Barre unique adresse + recherche : décider si le texte saisi est une
//! adresse ou une recherche DuckDuckGo.

use url::Url;

// DuckDuckGo (choix de ChatCarbo, 6 décembre 2026) : Qwant répondait souvent
// HTTP 403 et Ecosia un défi Cloudflare « Confirm you're not a robot » au
// User-Agent de Servo, qu'ils ne connaissent pas.

/// Page ouverte au démarrage.
pub const HOME_URL: &str = "https://duckduckgo.com/";

const SEARCH_URL: &str = "https://duckduckgo.com/";

/// Schémas acceptés tels quels quand l'utilisateur les tape explicitement.
const ALLOWED_SCHEMES: &[&str] = &["http", "https", "file", "about"];

/// Transforme le texte saisi en URL à charger.
///
/// - URL complète avec un schéma connu : chargée telle quelle.
/// - Texte sans espace qui ressemble à un nom d'hôte (`exemple.fr`,
///   `localhost:8080`, `192.168.1.1`) : préfixé par `https://`.
/// - Tout le reste : recherche DuckDuckGo.
pub fn resolve(input: &str) -> Url {
    let input = input.trim();
    if input.is_empty() {
        return Url::parse(HOME_URL).expect("URL d'accueil valide");
    }

    // Note : « localhost:8080 » se lit comme un schéma « localhost », d'où
    // la liste blanche de schémas avant d'accepter le résultat.
    if let Ok(url) = Url::parse(input) {
        let web = matches!(url.scheme(), "http" | "https");
        if ALLOWED_SCHEMES.contains(&url.scheme()) && (!web || url.has_host()) {
            return url;
        }
    }

    if looks_like_host(input)
        && let Ok(url) = Url::parse(&format!("https://{input}"))
    {
        return url;
    }

    search_url(input)
}

/// La saisie était un nom d'hôte sans schéma, complété en `https://`
/// (par exemple « hardware.fr »). Si ce site HTTPS échoue (certificat qui ne
/// couvre pas ce nom, port 443 fermé), on retente une fois en `http://`,
/// comme les autres navigateurs : le site redirige en général vers sa
/// bonne adresse HTTPS.
pub fn https_was_guessed(input: &str) -> bool {
    let input = input.trim();
    !input.is_empty()
        && !input.contains("://")
        && resolve(input).scheme() == "https"
        && looks_like_host(input)
}

/// La même adresse en `http://`, pour le repli ci-dessus.
pub fn http_fallback(url: &Url) -> Option<Url> {
    if url.scheme() != "https" {
        return None;
    }
    let mut fallback = url.clone();
    fallback.set_scheme("http").ok()?;
    Some(fallback)
}

/// URL de recherche DuckDuckGo pour une requête.
pub fn search_url(query: &str) -> Url {
    let mut url = Url::parse(SEARCH_URL).expect("URL de recherche valide");
    url.query_pairs_mut().append_pair("q", query);
    url
}

fn looks_like_host(input: &str) -> bool {
    if input.chars().any(char::is_whitespace) {
        return false;
    }
    let host = input.split(['/', '?', '#']).next().unwrap_or_default();
    let host_without_port = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    };
    if host_without_port.eq_ignore_ascii_case("localhost") {
        return true;
    }
    // Au moins un point, ni au début ni à la fin, et seulement des
    // caractères autorisés dans un nom d'hôte.
    match host_without_port.rsplit_once('.') {
        Some((name, tld)) => {
            !name.is_empty()
                && !tld.is_empty()
                && host_without_port
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '.')
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vide_donne_accueil() {
        assert_eq!(resolve("  ").as_str(), HOME_URL);
    }

    #[test]
    fn url_complete() {
        assert_eq!(resolve("https://servo.org/").as_str(), "https://servo.org/");
        assert_eq!(
            resolve("http://exemple.fr/a?b=1").as_str(),
            "http://exemple.fr/a?b=1"
        );
        assert_eq!(resolve("about:blank").as_str(), "about:blank");
    }

    #[test]
    fn nom_d_hote_nu() {
        assert_eq!(resolve("servo.org").as_str(), "https://servo.org/");
        assert_eq!(
            resolve("fr.wikipedia.org/wiki/Rust").as_str(),
            "https://fr.wikipedia.org/wiki/Rust"
        );
        assert_eq!(
            resolve("localhost:8080").as_str(),
            "https://localhost:8080/"
        );
        assert_eq!(resolve("192.168.1.1").as_str(), "https://192.168.1.1/");
    }

    #[test]
    fn recherche() {
        assert_eq!(
            resolve("navigateur rust").as_str(),
            "https://duckduckgo.com/?q=navigateur+rust"
        );
        assert_eq!(resolve("servo").as_str(), "https://duckduckgo.com/?q=servo");
        assert_eq!(
            resolve("c'est quoi 2.5").as_str(),
            "https://duckduckgo.com/?q=c%27est+quoi+2.5"
        );
    }

    #[test]
    fn repli_http() {
        assert!(https_was_guessed("hardware.fr"));
        assert!(https_was_guessed(" localhost:8080 "));
        assert!(!https_was_guessed("https://hardware.fr"));
        assert!(!https_was_guessed("navigateur rust"));
        assert_eq!(
            http_fallback(&resolve("hardware.fr")).unwrap().as_str(),
            "http://hardware.fr/"
        );
        assert!(http_fallback(&resolve("http://a.fr")).is_none());
    }

    #[test]
    fn schema_inconnu_devient_recherche() {
        assert_eq!(
            resolve("javascript:alert(1)").as_str(),
            "https://duckduckgo.com/?q=javascript%3Aalert%281%29"
        );
    }
}
