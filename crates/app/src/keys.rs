/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Touches winit vers le texte attendu par Slint.

use veloquin_ui::{Key as SlintKey, SharedString};
use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};

/// Texte Slint de la touche, ou `None` si Slint n'en a pas l'usage.
pub fn to_slint(event: &KeyEvent, ctrl: bool) -> Option<SharedString> {
    let named = match &event.logical_key {
        Key::Named(named) => *named,
        Key::Character(text) => return Some(character(text, ctrl)),
        _ => return event.text.as_ref().map(|t| SharedString::from(t.as_str())),
    };
    let key = match named {
        NamedKey::Space => return Some(" ".into()),
        NamedKey::Backspace => SlintKey::Backspace,
        NamedKey::Tab => SlintKey::Tab,
        NamedKey::Enter => SlintKey::Return,
        NamedKey::Escape => SlintKey::Escape,
        NamedKey::Delete => SlintKey::Delete,
        NamedKey::Insert => SlintKey::Insert,
        NamedKey::ArrowLeft => SlintKey::LeftArrow,
        NamedKey::ArrowRight => SlintKey::RightArrow,
        NamedKey::ArrowUp => SlintKey::UpArrow,
        NamedKey::ArrowDown => SlintKey::DownArrow,
        NamedKey::Home => SlintKey::Home,
        NamedKey::End => SlintKey::End,
        NamedKey::PageUp => SlintKey::PageUp,
        NamedKey::PageDown => SlintKey::PageDown,
        NamedKey::Shift => SlintKey::Shift,
        NamedKey::Control => SlintKey::Control,
        NamedKey::Alt => SlintKey::Alt,
        NamedKey::AltGraph => SlintKey::AltGr,
        NamedKey::Super | NamedKey::Meta => SlintKey::Meta,
        _ => return None,
    };
    Some(key.into())
}

/// Sous Windows, Ctrl+V peut arriver comme le caractère de contrôle U+0016.
/// Slint attend « v » avec Ctrl enfoncé.
fn character(text: &str, ctrl: bool) -> SharedString {
    let mut chars = text.chars();
    if let (Some(c), None, true) = (chars.next(), chars.next(), ctrl)
        && ('\u{1}'..='\u{1a}').contains(&c)
    {
        let letter = char::from(b'a' + (c as u8 - 1));
        return SharedString::from(letter.to_string().as_str());
    }
    SharedString::from(text)
}

#[cfg(test)]
mod tests {
    use super::character;

    #[test]
    fn ctrl_v_controle() {
        assert_eq!(character("\u{16}", true).as_str(), "v");
        assert_eq!(character("\u{1}", true).as_str(), "a");
        assert_eq!(character("é", false).as_str(), "é");
        assert_eq!(character("v", true).as_str(), "v");
    }
}
