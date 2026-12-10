/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Fichiers demandés par la page elle-même : liens `<a download>`, et
//! fichiers fabriqués en JavaScript (adresses `blob:` et `data:`, exports
//! CSV, FileSaver…).
//!
//! Servo 0.8 ignore l'attribut `download` : il navigue vers l'adresse, et
//! une adresse `blob:` donne une page vide. Le script `download_hook.js`,
//! injecté au début de chaque page, attrape ces liens et passe le fichier
//! par `console.log`, que Servo transmet à `show_console_message`. Chaque
//! message commence par un préfixe tiré au hasard au lancement : un
//! `console.log` ordinaire de la page n'est jamais pris pour un fichier.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;
use url::Url;

/// Au-delà, un fichier fabriqué par la page est refusé (il transite en
/// mémoire). Même limite dans `download_hook.js`.
pub const MAX_PAGE_FILE: usize = 100 * 1024 * 1024;

/// Transferts en cours au plus : une page qui en ouvre sans les finir ne
/// remplit pas la mémoire.
const MAX_TRANSFERS: usize = 8;

/// Un transfert sans nouvelles depuis si longtemps est abandonné (page
/// fermée en route).
const STALE_AFTER: Duration = Duration::from_secs(120);

/// Ce que l'application doit faire d'un message du script.
#[derive(Debug, PartialEq)]
pub enum PageFile {
    /// Lien http(s) avec l'attribut `download` : à retélécharger, avec le
    /// nom proposé par la page.
    Link { url: Url, name: String },
    /// Fichier fabriqué par la page, reçu en entier.
    Bytes {
        name: String,
        content_type: String,
        bytes: Vec<u8>,
    },
    /// Fichier illisible ou trop gros.
    Failed { name: String },
}

struct Transfer {
    started: Instant,
    name: String,
    content_type: String,
    bytes: Vec<u8>,
}

pub struct PageFiles {
    prefix: String,
    script: String,
    transfers: RefCell<HashMap<String, Transfer>>,
}

impl PageFiles {
    pub fn new() -> Self {
        let prefix = format!("\u{1}veloquin-file:{}:", random_token());
        let script = include_str!("download_hook.js").replace(
            "\"__VELOQUIN_PREFIX__\"",
            &serde_json::to_string(&prefix).expect("chaîne fixe"),
        );
        Self {
            prefix,
            script,
            transfers: RefCell::new(HashMap::new()),
        }
    }

    /// Script à injecter au début de chaque page.
    pub fn script(&self) -> &str {
        &self.script
    }

    /// Message de la console d'une page. `None` si ce n'est pas un message
    /// du script, ou s'il n'y a rien à faire tout de suite (morceau d'un
    /// fichier en cours).
    pub fn handle(&self, message: &str) -> Option<PageFile> {
        let body = message.strip_prefix(&self.prefix)?;
        let message: Value = serde_json::from_str(body).ok()?;
        let text = |key: &str| message.get(key).and_then(Value::as_str).unwrap_or_default();
        let id = message.get("id").map(Value::to_string).unwrap_or_default();
        let mut transfers = self.transfers.borrow_mut();
        match text("t") {
            "link" => {
                let url = Url::parse(text("url")).ok()?;
                if !matches!(url.scheme(), "http" | "https") {
                    return None;
                }
                Some(PageFile::Link {
                    url,
                    name: text("name").to_owned(),
                })
            }
            "begin" => {
                let size = message.get("size").and_then(Value::as_u64).unwrap_or(0);
                transfers.retain(|_, transfer| transfer.started.elapsed() < STALE_AFTER);
                if size > MAX_PAGE_FILE as u64 || transfers.len() >= MAX_TRANSFERS {
                    return Some(PageFile::Failed {
                        name: text("name").to_owned(),
                    });
                }
                transfers.insert(
                    id,
                    Transfer {
                        started: Instant::now(),
                        name: text("name").to_owned(),
                        content_type: text("type").to_owned(),
                        bytes: Vec::with_capacity(size as usize),
                    },
                );
                None
            }
            "chunk" => {
                let transfer = transfers.get_mut(&id)?;
                let decoded = STANDARD.decode(text("data"));
                match decoded {
                    Ok(chunk) if transfer.bytes.len() + chunk.len() <= MAX_PAGE_FILE => {
                        transfer.bytes.extend_from_slice(&chunk);
                        transfer.started = Instant::now();
                        None
                    }
                    _ => {
                        let transfer = transfers.remove(&id)?;
                        Some(PageFile::Failed {
                            name: transfer.name,
                        })
                    }
                }
            }
            "end" => {
                let transfer = transfers.remove(&id)?;
                Some(PageFile::Bytes {
                    name: transfer.name,
                    content_type: transfer.content_type,
                    bytes: transfer.bytes,
                })
            }
            "fail" => {
                log::info!("fichier de la page illisible : {}", text("why"));
                let name = transfers
                    .remove(&id)
                    .map(|transfer| transfer.name)
                    .unwrap_or_else(|| text("name").to_owned());
                Some(PageFile::Failed { name })
            }
            _ => None,
        }
    }
}

/// 128 bits imprévisibles pour la page : clés de hachage aléatoires du
/// système (`RandomState`), mêlées à l'heure.
fn random_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let mut token = String::new();
    for round in 0..2u8 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u128(nanos);
        hasher.write_u8(round);
        token.push_str(&format!("{:016x}", hasher.finish()));
    }
    token
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(files: &PageFiles, json: &str) -> Option<PageFile> {
        files.handle(&format!("{}{json}", files.prefix))
    }

    #[test]
    fn prefixe_dans_le_script() {
        let files = PageFiles::new();
        assert!(!files.script().contains("__VELOQUIN_PREFIX__"));
        assert!(files.script().contains(&files.prefix[1..]));
        assert_ne!(PageFiles::new().prefix, files.prefix);
    }

    #[test]
    fn console_ordinaire_ignoree() {
        let files = PageFiles::new();
        assert_eq!(
            files.handle(r#"{"t":"link","url":"https://a.test/x"}"#),
            None
        );
        assert_eq!(
            files.handle(r#"\u{1}veloquin-file:0000:{"t":"link","url":"https://a.test/x"}"#),
            None
        );
    }

    #[test]
    fn lien_http() {
        let files = PageFiles::new();
        assert_eq!(
            message(
                &files,
                r#"{"t":"link","url":"https://a.test/rapport","name":"r.pdf"}"#
            ),
            Some(PageFile::Link {
                url: Url::parse("https://a.test/rapport").unwrap(),
                name: "r.pdf".into()
            })
        );
        assert_eq!(
            message(
                &files,
                r#"{"t":"link","url":"file:///etc/passwd","name":""}"#
            ),
            None
        );
    }

    #[test]
    fn fichier_par_morceaux() {
        let files = PageFiles::new();
        let begin = r#"{"t":"begin","id":"k1","name":"a.csv","type":"text/csv","size":6}"#;
        assert_eq!(message(&files, begin), None);
        assert_eq!(
            message(&files, r#"{"t":"chunk","id":"k1","data":"YTti"}"#),
            None
        );
        assert_eq!(
            message(&files, r#"{"t":"chunk","id":"k1","data":"CjE7"}"#),
            None
        );
        assert_eq!(
            message(&files, r#"{"t":"end","id":"k1"}"#),
            Some(PageFile::Bytes {
                name: "a.csv".into(),
                content_type: "text/csv".into(),
                bytes: b"a;b\n1;".to_vec()
            })
        );
        // Fin inconnue : rien.
        assert_eq!(message(&files, r#"{"t":"end","id":"k1"}"#), None);
    }

    #[test]
    fn trop_gros_ou_illisible() {
        let files = PageFiles::new();
        let huge = format!(
            r#"{{"t":"begin","id":1,"name":"g.bin","type":"","size":{}}}"#,
            MAX_PAGE_FILE + 1
        );
        assert_eq!(
            message(&files, &huge),
            Some(PageFile::Failed {
                name: "g.bin".into()
            })
        );
        message(
            &files,
            r#"{"t":"begin","id":2,"name":"b.bin","type":"","size":3}"#,
        );
        assert_eq!(
            message(&files, r#"{"t":"chunk","id":2,"data":"!!!"}"#),
            Some(PageFile::Failed {
                name: "b.bin".into()
            })
        );
    }
}
