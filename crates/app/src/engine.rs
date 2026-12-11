/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Servo derrière la couche « moteur » (`veloquin_core::Engine`). La
//! WebView de secours l'implémente dans `veloquin-webview`.

use servo::{JSValue, WebView};
use url::Url;
use veloquin_core::{Engine, EngineKind, ScriptCallback};

/// La page de l'onglet unique, affichée par Servo.
pub struct ServoPage(pub WebView);

impl Engine for ServoPage {
    fn kind(&self) -> EngineKind {
        EngineKind::Servo
    }

    fn url(&self) -> Option<Url> {
        self.0.url()
    }

    fn load(&self, url: &Url) {
        self.0.load(url.clone());
    }

    fn reload(&self) {
        self.0.reload();
    }

    fn can_go_back(&self) -> bool {
        self.0.can_go_back()
    }

    fn can_go_forward(&self) -> bool {
        self.0.can_go_forward()
    }

    fn go_back(&self) {
        if self.0.can_go_back() {
            self.0.go_back(1);
        }
    }

    fn go_forward(&self) {
        if self.0.can_go_forward() {
            self.0.go_forward(1);
        }
    }

    fn zoom(&self) -> f32 {
        self.0.page_zoom()
    }

    fn set_zoom(&self, zoom: f32) {
        self.0.set_page_zoom(zoom);
    }

    fn set_focused(&self, focused: bool) {
        self.0.set_focused(focused);
    }

    fn set_hidden(&self, hidden: bool) {
        // Servo met alors la page en veille : minuteurs JS ralentis à la
        // préférence `js_timers_minimum_duration` (1 s), animations CSS et
        // requestAnimationFrame arrêtés, plus aucune image produite.
        if hidden {
            self.0.hide();
        } else {
            self.0.show();
        }
    }

    fn run_script(&self, script: String, callback: ScriptCallback) {
        self.0.evaluate_javascript(script, move |result| {
            callback(match result {
                Ok(JSValue::String(text)) => Some(text),
                Ok(_) => None,
                Err(error) => {
                    log::debug!("script non exécuté : {error:?}");
                    None
                }
            });
        });
    }
}
