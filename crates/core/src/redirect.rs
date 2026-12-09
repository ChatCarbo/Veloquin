/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Page de remplacement pour une adresse nettoyée de ses paramètres de
//! pistage, commune aux deux moteurs (Servo et WebView du système).

use url::Url;

/// Une page vide qui part aussitôt vers `cleaned`. `location.replace` ne
/// laisse pas d'entrée dans l'historique : Précédent ne retombe pas dessus.
///
/// L'adresse est écrite comme chaîne JSON, sans jamais pouvoir fermer la
/// balise `<script>` : pas de concaténation de texte brut dans du code.
pub fn redirect_page(cleaned: &Url) -> String {
    let target = json_string(cleaned.as_str());
    format!(
        "<!doctype html><meta name=\"referrer\" content=\"no-referrer\">\
         <script>location.replace({target})</script>"
    )
}

/// Chaîne JavaScript/JSON entre guillemets, sûre dans un `<script>` HTML.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            // Ni « </script> » ni « <!-- » possibles dans le script.
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_de_redirection() {
        let url = Url::parse("https://ex.fr/a?id=3#haut").unwrap();
        assert_eq!(
            redirect_page(&url),
            "<!doctype html><meta name=\"referrer\" content=\"no-referrer\">\
             <script>location.replace(\"https://ex.fr/a?id=3#haut\")</script>"
        );
    }

    #[test]
    fn rien_ne_sort_de_la_chaine() {
        assert_eq!(
            json_string("a\"b\\c</script><!--\n"),
            "\"a\\\"b\\\\c\\u003c/script\\u003e\\u003c!--\\u000a\""
        );
        // Même une adresse tordue reste dans sa chaîne.
        let url = Url::parse("https://ex.fr/?q=\"</script>#\"<x>").unwrap();
        let page = redirect_page(&url);
        assert_eq!(page.matches("</script>").count(), 1);
        assert!(page.ends_with(")</script>"));
    }
}
