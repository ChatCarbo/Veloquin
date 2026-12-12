/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Fenêtre qui affiche la cause d'un plantage.
//!
//! En release sous Windows, Veloquin n'a pas de console et n'écrit aucun
//! journal sur le disque (zéro trace) : sans cette fenêtre, un plantage
//! ferme le navigateur sans rien dire. Le texte d'une boîte de message
//! Windows se copie avec Ctrl+C.
//!
//! Seules les paniques du fil principal sont affichées : celles des fils de
//! Servo (scripts d'une page) sont rattrapées par Servo, qui recharge la
//! page.

use std::panic::PanicHookInfo;

/// Diagnostic : lancé depuis une invite de commandes avec la variable
/// `RUST_LOG` définie (par exemple `set RUST_LOG=warn`), Veloquin affiche son
/// journal dans cette invite. Rien n'est écrit sur le disque. Sans
/// `RUST_LOG`, ou lancé depuis l'Explorateur, rien ne change.
pub fn attach_console_for_logs() {
    #[cfg(windows)]
    if std::env::var_os("RUST_LOG").is_some() {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
        };
        // SAFETY : simples appels système, sans pointeur.
        unsafe {
            // Sortie d'erreur déjà redirigée (par exemple vers un fichier par
            // tools/measure-energy.ps1 -Journal) : on la garde.
            let stderr = GetStdHandle(STD_ERROR_HANDLE);
            if stderr.is_null() || stderr == INVALID_HANDLE_VALUE {
                AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}

/// Installe la fenêtre, en gardant le comportement précédent (message sur
/// la sortie d'erreur).
pub fn install(app: &'static str, version: &'static str) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        if std::thread::current().name() == Some("main") {
            show(&describe(app, version, info));
        }
    }));
}

fn describe(app: &str, version: &str, info: &PanicHookInfo<'_>) -> String {
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(sans message)".to_owned());
    let location = info
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()))
        .unwrap_or_default();
    format!(
        "{app} {version} s'est arrêté / stopped.\n\n{message}\n{location}\n\n\
         Ctrl+C copie ce texte / copies this text."
    )
}

#[cfg(windows)]
fn show(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let text = wide(text);
    let caption = wide("Veloquin");
    // SAFETY : chaînes UTF-16 terminées par un zéro, vivantes pendant
    // l'appel ; pas de fenêtre parente.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show(_text: &str) {
    // Sous Linux, le message est déjà sur la sortie d'erreur.
}
