/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Réveil de la boucle d'événements winit depuis les threads de Servo.

use servo::EventLoopWaker;
use winit::event_loop::{EventLoop, EventLoopProxy};

/// Événement utilisateur envoyé à la boucle winit quand Servo a du travail.
#[derive(Debug, Clone, Copy)]
pub struct WakerEvent;

/// Implémentation de [`EventLoopWaker`] : Servo l'appelle depuis n'importe
/// quel thread, on poste alors un [`WakerEvent`] dans la boucle winit, qui
/// répondra par `Servo::spin_event_loop()` sur le thread principal.
#[derive(Clone)]
pub struct Waker(EventLoopProxy<WakerEvent>);

impl Waker {
    pub fn new(event_loop: &EventLoop<WakerEvent>) -> Self {
        Self(event_loop.create_proxy())
    }
}

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        // L'envoi n'échoue que si la boucle est déjà fermée : rien à faire.
        if let Err(error) = self.0.send_event(WakerEvent) {
            log::debug!("Boucle d'événements fermée, réveil ignoré : {error}");
        }
    }
}
