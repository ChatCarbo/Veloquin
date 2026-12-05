/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

fn main() {
    // Polices et traductions intégrées au binaire : aucun fichier à lire
    // sur disque au démarrage.
    let config = slint_build::CompilerConfiguration::new()
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles)
        .with_bundled_translations("lang");
    slint_build::compile_with_config("ui/veloquin.slint", config).expect("compilation Slint");
    println!("cargo:rerun-if-changed=lang");
}
