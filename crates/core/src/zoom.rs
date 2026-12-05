// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Paliers de zoom de la page (boutons − et + de la rangée, Ctrl+− / Ctrl+=).

/// Paliers proposés, comme dans les autres navigateurs.
pub const ZOOM_LEVELS: [f32; 13] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
];

/// Palier suivant (plus grand), ou le maximum.
pub fn zoom_in(current: f32) -> f32 {
    ZOOM_LEVELS
        .iter()
        .copied()
        .find(|&level| level > current + 0.001)
        .unwrap_or(ZOOM_LEVELS[ZOOM_LEVELS.len() - 1])
}

/// Palier précédent (plus petit), ou le minimum.
pub fn zoom_out(current: f32) -> f32 {
    ZOOM_LEVELS
        .iter()
        .rev()
        .copied()
        .find(|&level| level < current - 0.001)
        .unwrap_or(ZOOM_LEVELS[0])
}

/// Zoom en pourcentage arrondi, pour l'affichage.
pub fn zoom_percent(zoom: f32) -> i32 {
    (zoom * 100.0).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_up_and_down() {
        assert_eq!(zoom_in(1.0), 1.1);
        assert_eq!(zoom_out(1.0), 0.9);
        assert_eq!(zoom_out(zoom_in(1.0)), 1.0);
    }

    #[test]
    fn clamps_at_the_ends() {
        assert_eq!(zoom_in(3.0), 3.0);
        assert_eq!(zoom_out(0.5), 0.5);
    }

    #[test]
    fn snaps_between_levels() {
        assert_eq!(zoom_in(1.05), 1.1);
        assert_eq!(zoom_out(1.05), 1.0);
    }

    #[test]
    fn percent() {
        assert_eq!(zoom_percent(0.67), 67);
        assert_eq!(zoom_percent(1.25), 125);
    }
}
