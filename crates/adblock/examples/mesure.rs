/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Mesure du moteur avec les vraies listes : téléchargement, compilation,
//! relecture et coût d'une vérification de requête.
//!
//! `cargo run --release -p veloquin-adblock --example mesure -- [dossier]`

use std::time::Instant;

use url::Url;
use veloquin_adblock::lists::{self, FilterStore};
use veloquin_adblock::{AdBlocker, ResourceKind};

fn main() {
    let dir = std::env::args()
        .nth(1)
        .map(Into::into)
        .unwrap_or_else(|| std::env::temp_dir().join("veloquin-mesure"));
    let store = FilterStore::new(dir);
    let start = Instant::now();
    let blocker = store
        .refresh(false, |url| lists::download(url, "Veloquin-mesure"))
        .or_else(|| store.load())
        .expect("listes indisponibles");
    println!(
        "téléchargement + compilation : {} ms",
        start.elapsed().as_millis()
    );

    let bytes = blocker.serialize();
    let start = Instant::now();
    let blocker = AdBlocker::deserialize(&bytes).unwrap();
    println!(
        "relecture : {} ms pour {} Ko",
        start.elapsed().as_millis(),
        bytes.len() / 1024
    );

    let page = Url::parse("https://www.lemonde.fr/").unwrap();
    let urls = [
        "https://securepubads.g.doubleclick.net/tag/js/gpt.js",
        "https://www.google-analytics.com/analytics.js",
        "https://www.lemonde.fr/bucket/app.js",
        "https://img.lemde.fr/2026/12/06/photo.jpg",
        "https://cdn.example.org/lib/jquery.min.js",
    ];
    for url in urls {
        let url = Url::parse(url).unwrap();
        println!(
            "{url} -> {}",
            blocker.should_block(&url, Some(&page), ResourceKind::Script)
        );
    }
    let n = 10_000;
    let parsed: Vec<Url> = urls.iter().map(|u| Url::parse(u).unwrap()).collect();
    let start = Instant::now();
    for i in 0..n {
        let url = &parsed[i % parsed.len()];
        std::hint::black_box(blocker.should_block(url, Some(&page), ResourceKind::Script));
    }
    println!(
        "vérification : {:.1} µs par requête",
        start.elapsed().as_secs_f64() * 1e6 / n as f64
    );
    let cosmetics = blocker.page_cosmetics(&page);
    println!(
        "cosmétique lemonde.fr : {} sélecteurs propres au site",
        cosmetics.hide_selectors.len()
    );
}
