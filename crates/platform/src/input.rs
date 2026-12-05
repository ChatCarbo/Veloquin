/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Traduction des événements d'entrée winit (souris, molette, clavier)
//! vers les événements d'entrée de Servo.

use std::str::FromStr;

use servo::{
    Code, DevicePoint, InputEvent, Key, KeyState, KeyboardEvent, Location, Modifiers, MouseButton,
    MouseButtonAction, MouseButtonEvent, MouseMoveEvent, NamedKey, WebViewPoint, WheelDelta,
    WheelEvent, WheelMode,
};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseScrollDelta};
use winit::keyboard::{KeyLocation, ModifiersState, PhysicalKey};

/// Hauteur d'une « ligne » de molette, en pixels physiques (même valeur que
/// l'exemple minimal de Servo et servoshell).
const LINE_HEIGHT: f64 = 76.0;

/// Position du pointeur winit (pixels physiques) vers un point Servo.
pub fn point(position: PhysicalPosition<f64>) -> WebViewPoint {
    DevicePoint::new(position.x as f32, position.y as f32).into()
}

pub fn mouse_move(position: PhysicalPosition<f64>) -> InputEvent {
    InputEvent::MouseMove(MouseMoveEvent::new(point(position)))
}

pub fn mouse_button(
    state: ElementState,
    button: winit::event::MouseButton,
    position: PhysicalPosition<f64>,
) -> InputEvent {
    let action = match state {
        ElementState::Pressed => MouseButtonAction::Down,
        ElementState::Released => MouseButtonAction::Up,
    };
    let button = match button {
        winit::event::MouseButton::Left => MouseButton::Primary,
        winit::event::MouseButton::Middle => MouseButton::Auxiliary,
        winit::event::MouseButton::Right => MouseButton::Secondary,
        winit::event::MouseButton::Back => MouseButton::Back,
        winit::event::MouseButton::Forward => MouseButton::Forward,
        winit::event::MouseButton::Other(value) => MouseButton::Other(value),
    };
    InputEvent::MouseButton(MouseButtonEvent::new(action, button, point(position)))
}

pub fn wheel(delta: MouseScrollDelta, position: PhysicalPosition<f64>) -> InputEvent {
    let (x, y, mode) = match delta {
        MouseScrollDelta::LineDelta(dx, dy) => (
            dx as f64 * LINE_HEIGHT,
            dy as f64 * LINE_HEIGHT,
            WheelMode::DeltaLine,
        ),
        MouseScrollDelta::PixelDelta(delta) => (delta.x, delta.y, WheelMode::DeltaPixel),
    };
    InputEvent::Wheel(WheelEvent::new(
        WheelDelta { x, y, z: 0.0, mode },
        point(position),
    ))
}

pub fn modifiers(state: ModifiersState) -> Modifiers {
    let mut modifiers = Modifiers::empty();
    modifiers.set(Modifiers::SHIFT, state.shift_key());
    modifiers.set(Modifiers::CONTROL, state.control_key());
    modifiers.set(Modifiers::ALT, state.alt_key());
    modifiers.set(Modifiers::META, state.super_key());
    modifiers
}

/// Convertit un événement clavier winit. Les noms de touches et de codes
/// physiques de winit suivent la spécification W3C UI Events, comme
/// `keyboard-types` côté Servo : on passe donc par leur nom.
pub fn keyboard(event: &winit::event::KeyEvent, modifiers_state: ModifiersState) -> InputEvent {
    let state = match event.state {
        ElementState::Pressed => KeyState::Down,
        ElementState::Released => KeyState::Up,
    };
    let key = logical_key(&event.logical_key);
    let code = match event.physical_key {
        PhysicalKey::Code(code) => Code::from_str(&format!("{code:?}")).unwrap_or_default(),
        PhysicalKey::Unidentified(_) => Code::Unidentified,
    };
    let location = match event.location {
        KeyLocation::Standard => Location::Standard,
        KeyLocation::Left => Location::Left,
        KeyLocation::Right => Location::Right,
        KeyLocation::Numpad => Location::Numpad,
    };
    InputEvent::Keyboard(KeyboardEvent::new_without_event(
        state,
        key,
        code,
        location,
        modifiers(modifiers_state),
        event.repeat,
        false,
    ))
}

fn logical_key(key: &winit::keyboard::Key) -> Key {
    use winit::keyboard::{Key as WKey, NamedKey as WNamed};
    match key {
        WKey::Character(text) => Key::Character(text.to_string()),
        // En W3C, la barre d'espace est un caractère, pas une touche nommée.
        WKey::Named(WNamed::Space) => Key::Character(" ".into()),
        WKey::Named(WNamed::Super) => Key::Named(NamedKey::Meta),
        WKey::Named(named) => {
            Key::Named(NamedKey::from_str(&format!("{named:?}")).unwrap_or(NamedKey::Unidentified))
        }
        WKey::Unidentified(_) | WKey::Dead(_) => Key::Named(NamedKey::Unidentified),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::{Key as WKey, NamedKey as WNamed, SmolStr};

    #[test]
    fn touches_nommees() {
        assert_eq!(
            logical_key(&WKey::Named(WNamed::Enter)),
            Key::Named(NamedKey::Enter)
        );
        assert_eq!(
            logical_key(&WKey::Named(WNamed::ArrowLeft)),
            Key::Named(NamedKey::ArrowLeft)
        );
        assert_eq!(
            logical_key(&WKey::Named(WNamed::Backspace)),
            Key::Named(NamedKey::Backspace)
        );
        assert_eq!(
            logical_key(&WKey::Named(WNamed::Space)),
            Key::Character(" ".into())
        );
    }

    #[test]
    fn caracteres() {
        assert_eq!(
            logical_key(&WKey::Character(SmolStr::new("é"))),
            Key::Character("é".into())
        );
    }

    #[test]
    fn codes_physiques() {
        use winit::keyboard::KeyCode;
        assert_eq!(
            Code::from_str(&format!("{:?}", KeyCode::KeyA)).unwrap(),
            Code::KeyA
        );
        assert_eq!(
            Code::from_str(&format!("{:?}", KeyCode::ShiftLeft)).unwrap(),
            Code::ShiftLeft
        );
    }
}
