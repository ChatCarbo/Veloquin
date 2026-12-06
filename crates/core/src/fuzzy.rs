/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Recherche approximative des favoris, sur le titre et le domaine.
//!
//! Tolérante aux lettres manquantes : « gh » trouve github.com. Le score va
//! de 0 (faible) à 1 (exact) et règle la luminosité de la suggestion.

/// Score d'un favori pour la saisie, ou `None` s'il ne correspond pas.
pub fn score(query: &str, title: &str, url: &str) -> Option<f32> {
    let query = fold(query.trim());
    if query.is_empty() {
        return None;
    }
    let address = fold(strip_scheme(url));
    let domain = address
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .trim_start_matches("www.")
        .to_owned();

    // Une saisie qui ressemble à une adresse se compare à l'adresse entière.
    let address_score = if query.contains(['/', '.']) {
        let address = address.trim_start_matches("www.");
        if address.trim_end_matches('/') == query.trim_end_matches('/') {
            Some(1.0)
        } else if address.starts_with(&query) {
            Some(0.8 + 0.15 * ratio(&query, address))
        } else {
            None
        }
    } else {
        None
    };

    [
        score_text(&query, &fold(title)),
        score_text(&query, &domain),
        address_score,
    ]
    .into_iter()
    .flatten()
    .max_by(f32::total_cmp)
}

fn score_text(query: &str, text: &str) -> Option<f32> {
    if text.is_empty() {
        return None;
    }
    let r = ratio(query, text);
    if text == query {
        return Some(1.0);
    }
    if text.starts_with(query) {
        return Some(0.8 + 0.15 * r);
    }
    if text
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word.starts_with(query))
    {
        return Some(0.65 + 0.15 * r);
    }
    if text.contains(query) {
        return Some(0.5 + 0.15 * r);
    }
    subsequence(query, text).map(|tightness| 0.15 + 0.3 * tightness)
}

/// Lettres de la saisie retrouvées dans l'ordre. Retourne la compacité de
/// la correspondance (1 = lettres contiguës), avec un bonus si la première
/// lettre ouvre le texte.
fn subsequence(query: &str, text: &str) -> Option<f32> {
    let text: Vec<char> = text.chars().collect();
    let mut position = 0;
    let mut first = None;
    let mut last = 0;
    for wanted in query.chars().filter(|c| !c.is_whitespace()) {
        let found = text[position..].iter().position(|&c| c == wanted)? + position;
        first.get_or_insert(found);
        last = found;
        position = found + 1;
    }
    let first = first?;
    let span = (last - first + 1) as f32;
    let letters = query.chars().filter(|c| !c.is_whitespace()).count() as f32;
    let tightness = letters / span;
    let start_bonus = if first == 0 { 1.0 } else { 0.6 };
    Some((tightness * start_bonus).clamp(0.0, 1.0))
}

fn ratio(query: &str, text: &str) -> f32 {
    (query.chars().count() as f32 / text.chars().count().max(1) as f32).min(1.0)
}

fn strip_scheme(url: &str) -> &str {
    url.split_once("://").map_or(url, |(_, rest)| rest)
}

/// Minuscules sans accents : « Wikipédia » se trouve en tapant « wikipedia ».
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lettres_manquantes() {
        assert!(score("gh", "GitHub", "https://github.com/").is_some());
        assert!(score("gthb", "Accueil", "https://github.com/").is_some());
        assert!(score("hg", "GitHub", "https://github.com/").is_none());
    }

    #[test]
    fn accents_ignores() {
        assert_eq!(
            score("wikipedia", "Wikipédia", "https://fr.wikipedia.org/"),
            Some(1.0)
        );
    }

    #[test]
    fn ordre_des_scores() {
        let url = "https://www.github.com/";
        let exact = score("github", "GitHub", url).unwrap();
        let prefix = score("git", "GitHub", url).unwrap();
        let word = score("hub", "Git Hub", url).unwrap();
        let loose = score("gh", "GitHub", url).unwrap();
        assert!(
            exact > prefix && prefix > word && word > loose,
            "{exact} {prefix} {word} {loose}"
        );
    }

    #[test]
    fn adresse_tapee() {
        let s = score(
            "github.com/servo",
            "Servo",
            "https://github.com/servo/servo",
        )
        .unwrap();
        assert!(s > 0.8);
        assert_eq!(
            score("github.com", "X", "https://www.github.com/"),
            Some(1.0)
        );
    }
}
