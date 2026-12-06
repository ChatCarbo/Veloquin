/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Filtres cosmétiques : masquer les emplacements de pub restés vides.
//!
//! Servo 0.8 permet d'exécuter du JavaScript dans la page
//! (`WebView::evaluate_javascript`) et d'en recevoir le résultat. Veloquin
//! s'en sert en deux temps, à chaque page :
//!
//! 1. une feuille de style `<style>` reçoit les sélecteurs propres au site,
//!    et le script renvoie les classes et identifiants présents dans la
//!    page ;
//! 2. Veloquin cherche les règles génériques qui visent ces classes ou ces
//!    identifiants, et les ajoute à la même feuille.
//!
//! Le second temps est rejoué quand la page a fini de charger : seules les
//! classes nouvelles sont renvoyées. Les scriptlets anti-adblock ne sont pas
//! injectés en v1.0 (ils demandent les ressources de uBlock Origin).

/// Identifiant de la feuille de style ajoutée à la page.
const STYLE_ID: &str = "__veloquin_cosmetic";

/// Règles CSS qui masquent ces sélecteurs, une règle par sélecteur : un seul
/// sélecteur que Servo ne comprend pas invaliderait sinon toute la liste.
pub fn hide_css(selectors: &[String]) -> String {
    let mut css = String::new();
    for selector in selectors {
        // Un sélecteur ne doit pas pouvoir fermer la règle et en ouvrir une
        // autre.
        if selector.is_empty() || selector.contains(['{', '}']) {
            continue;
        }
        css.push_str(selector);
        css.push_str("{display:none!important}\n");
    }
    css
}

/// Script à exécuter dans la page : ajoute `css` à la feuille de Veloquin
/// et, si `collect`, renvoie les classes et identifiants pas encore vus
/// (voir [`parse_collected`]).
pub fn page_script(css: &str, collect: bool) -> String {
    let collect_body = if collect {
        "var seen=window.__veloquinSeen||(window.__veloquinSeen={c:{},i:{}});\
         var c=[],ids=[],els=d.querySelectorAll('[class],[id]');\
         for(var k=0;k<els.length;k++){var e=els[k];\
         if(e.id&&!seen.i[e.id]){seen.i[e.id]=1;ids.push(e.id);}\
         var cl=e.classList;if(cl)for(var j=0;j<cl.length;j++){var n=cl[j];\
         if(!seen.c[n]){seen.c[n]=1;c.push(n);}}}\
         return c.join(' ')+'\\n'+ids.join(' ');"
    } else {
        "return '';"
    };
    format!(
        "(function(css){{var d=document;\
         if(css){{var s=d.getElementById('{STYLE_ID}');\
         if(!s){{s=d.createElement('style');s.id='{STYLE_ID}';\
         (d.head||d.documentElement).appendChild(s);}}\
         s.textContent+=css;}}\
         {collect_body}}})({})",
        js_string(css)
    )
}

/// Classes et identifiants renvoyés par [`page_script`].
pub fn parse_collected(result: &str) -> (Vec<String>, Vec<String>) {
    let (classes, ids) = result.split_once('\n').unwrap_or((result, ""));
    let words = |s: &str| s.split_whitespace().map(str::to_owned).collect();
    (words(classes), words(ids))
}

/// Littéral de chaîne JavaScript.
fn js_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            '<' => out.push_str("\\x3c"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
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
    fn une_regle_par_selecteur() {
        let css = hide_css(&[".pub".into(), "#a > b".into(), "x{}y".into()]);
        assert_eq!(
            css,
            ".pub{display:none!important}\n#a > b{display:none!important}\n"
        );
    }

    #[test]
    fn chaine_js_echappee() {
        assert_eq!(js_string("a\"b\\c\nd</"), "\"a\\\"b\\\\c\\nd\\x3c/\"");
    }

    #[test]
    fn script_sans_collecte() {
        let script = page_script("", false);
        assert!(script.ends_with("return '';})(\"\")"));
    }

    #[test]
    fn lecture_du_resultat() {
        let (classes, ids) = parse_collected("pub banniere\nhaut");
        assert_eq!(classes, vec!["pub", "banniere"]);
        assert_eq!(ids, vec!["haut"]);
        assert_eq!(parse_collected(""), (vec![], vec![]));
    }
}
