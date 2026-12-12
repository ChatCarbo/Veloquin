/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Couche « moteur » : ce que l'interface, la barre, les favoris et le
//! blocage pub demandent à la page, quel que soit le moteur qui l'affiche.
//!
//! Deux moteurs (spec, « Deux moteurs ») : Servo par défaut, et la WebView
//! du système en secours (WebView2 sous Windows), choisie par l'utilisateur
//! seulement. Un troisième (Ladybird) n'aurait qu'à implémenter ce trait.

use url::Url;

/// Moteur qui affiche la page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineKind {
    /// Moteur par défaut, à chaque lancement.
    Servo,
    /// WebView du système, en secours.
    System,
}

impl EngineKind {
    /// Nom affiché dans l'infobulle de l'icône « moteur ». Noms propres :
    /// pas de traduction.
    pub fn name(self) -> &'static str {
        match self {
            Self::Servo => "Servo",
            Self::System if cfg!(windows) => "WebView2",
            Self::System if cfg!(target_os = "android") => "Android System WebView",
            Self::System => "WebKitGTK",
        }
    }

    /// L'autre moteur, celui de la bascule.
    pub fn other(self) -> Self {
        match self {
            Self::Servo => Self::System,
            Self::System => Self::Servo,
        }
    }
}

/// Résultat d'un script exécuté dans la page : sa valeur si c'est une
/// chaîne, `None` sinon ou en cas d'erreur.
pub type ScriptCallback = Box<dyn FnOnce(Option<String>)>;

/// Une page affichée par un moteur. Toutes les méthodes sont appelées sur
/// le thread de l'interface.
pub trait Engine {
    fn kind(&self) -> EngineKind;
    /// Adresse de la page affichée.
    fn url(&self) -> Option<Url>;
    fn load(&self, url: &Url);
    fn reload(&self);
    fn can_go_back(&self) -> bool;
    fn can_go_forward(&self) -> bool;
    fn go_back(&self);
    fn go_forward(&self);
    /// Taille d'affichage de la page (1.0 = 100 %).
    fn zoom(&self) -> f32;
    fn set_zoom(&self, zoom: f32);
    /// Donne (ou retire) le clavier à la page.
    fn set_focused(&self, focused: bool);
    /// Fenêtre réduite (`true`) ou de nouveau visible (`false`) : la page
    /// passe en veille, minuteurs JS ralentis à 1 Hz, plus d'animation ni
    /// de rendu (phase P4, énergie).
    fn set_hidden(&self, hidden: bool);
    /// Exécute un script dans la page (filtres cosmétiques). `callback` est
    /// appelé au plus une fois : avec le résultat, ou avec `None` si le
    /// script échoue, y compris quand le moteur le refuse d'emblée. Il peut
    /// arriver après un changement de page : l'appelant vérifie que la page
    /// est toujours la même.
    fn run_script(&self, script: String, callback: ScriptCallback);
}

#[cfg(test)]
mod tests {
    use super::EngineKind;

    #[test]
    fn bascule() {
        assert_eq!(EngineKind::Servo.other(), EngineKind::System);
        assert_eq!(EngineKind::System.other(), EngineKind::Servo);
        assert_eq!(EngineKind::Servo.name(), "Servo");
    }
}
