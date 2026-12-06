/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Sous Windows : icône Veloquin et informations de version embarquées
//! dans `veloquin.exe` (Explorateur, barre des tâches, raccourcis).
//! L'icône `assets/veloquin.ico` est générée depuis `assets/veloquin.svg`
//! (16 à 256 px, voir docs/build-windows.md).

fn main() {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon = manifest.join("../../assets/veloquin.ico");
    println!("cargo:rerun-if-changed={}", icon.display());

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        // Identifiant 1 : celui que la fenêtre relit au démarrage
        // (veloquin_platform::window_style::APP_ICON_ID).
        resource
            .set_icon_with_id(&icon.to_string_lossy(), "1")
            .set("ProductName", "Veloquin")
            .set("FileDescription", "Veloquin")
            .set("CompanyName", "ChatCarbo");
        if let Err(error) = resource.compile() {
            panic!("ressources Windows (icône) non compilées : {error}");
        }
    }
}
