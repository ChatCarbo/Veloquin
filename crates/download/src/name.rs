/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Nom et emplacement du fichier téléchargé.

use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;
use url::Url;

/// Suffixe des fichiers en cours : « rapport.pdf.veloquin.part ». Assez
/// particulier pour que Veloquin puisse effacer au démarrage ceux qu'un
/// plantage a laissés, sans toucher aux fichiers d'autres logiciels.
pub const PART_SUFFIX: &str = ".veloquin.part";

/// Nom utilisé quand ni l'en-tête ni l'adresse n'en donnent un.
pub(crate) const DEFAULT_NAME: &str = "download";

/// Longueur maximale d'un nom, en caractères (Windows limite le chemin
/// entier ; on garde de la marge pour le dossier et « (12) »).
const MAX_NAME: usize = 150;

/// Extensions qui annoncent un fichier à enregistrer, et non une page à
/// afficher : ces liens partent directement en téléchargement, sans que
/// Servo charge le fichier. Les autres téléchargements sont repérés après
/// coup (Servo affiche « Unknown content type »).
const DOWNLOAD_EXTENSIONS: &[&str] = &[
    // Archives et images disque
    "zip",
    "7z",
    "rar",
    "gz",
    "tgz",
    "bz2",
    "xz",
    "zst",
    "tar",
    "iso",
    "img",
    "cab",
    // Programmes et paquets
    "exe",
    "msi",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "dmg",
    "pkg",
    "deb",
    "rpm",
    "apk",
    "aab",
    "appimage",
    "flatpak",
    "snap",
    "jar",
    "bin",
    "torrent",
    // Documents que Servo n'affiche pas
    "pdf",
    "doc",
    "docx",
    "xls",
    "xlsx",
    "ppt",
    "pptx",
    "odt",
    "ods",
    "odp",
    "rtf",
    "epub",
];

/// Doubles extensions gardées ensemble : « archive (1).tar.gz ».
const COMPOUND_EXTENSIONS: &[&str] = &[".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"];

/// L'adresse désigne-t-elle, à son extension, un fichier à télécharger ?
pub fn looks_like_download(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(last) = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
    else {
        return false;
    };
    let last = percent_decode_str(last).decode_utf8_lossy();
    match last.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => DOWNLOAD_EXTENSIONS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(extension)),
        _ => false,
    }
}

/// Nom du fichier : celui de l'en-tête `Content-Disposition` s'il y en a
/// un, sinon le dernier segment de l'adresse, nettoyé pour le système de
/// fichiers. Si le nom n'a pas d'extension, celle du type MIME est ajoutée.
pub fn file_name(disposition: Option<&str>, url: &Url, content_type: Option<&str>) -> String {
    let from_header = disposition.and_then(disposition_name);
    let from_url = || {
        url.path_segments()
            .and_then(|mut segments| segments.next_back())
            .map(|last| percent_decode_str(last).decode_utf8_lossy().into_owned())
    };
    let raw = from_header.or_else(from_url).unwrap_or_default();
    let mut name = sanitize(&raw);
    if name.is_empty() {
        name = DEFAULT_NAME.to_owned();
    }
    if !name.contains('.')
        && let Some(extension) = content_type.and_then(extension_for)
    {
        name.push('.');
        name.push_str(extension);
    }
    name
}

/// Nom d'un fichier fabriqué par la page (`blob:`, `data:`) : nom proposé
/// par l'attribut `download`, nettoyé, avec l'extension du type MIME s'il
/// n'en a pas.
pub(crate) fn page_file_name(proposed: &str, content_type: Option<&str>) -> String {
    let mut name = sanitize(proposed);
    if name.is_empty() {
        name = DEFAULT_NAME.to_owned();
    }
    if !name.contains('.')
        && let Some(extension) = content_type.and_then(extension_for)
    {
        name.push('.');
        name.push_str(extension);
    }
    name
}

/// L'en-tête `Content-Disposition` donne-t-il un nom de fichier ?
pub(crate) fn has_file_name(header: &str) -> bool {
    disposition_name(header).is_some_and(|name| !sanitize(&name).is_empty())
}

/// Nom tiré de `Content-Disposition` : `filename*` (RFC 6266, UTF-8 encodé
/// en pourcentage) l'emporte sur `filename`.
fn disposition_name(header: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for part in split_parameters(header) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "filename*" => {
                // charset'langue'valeur-encodée
                let mut pieces = value.splitn(3, '\'');
                let charset = pieces.next().unwrap_or_default();
                let _language = pieces.next();
                if let Some(encoded) = pieces.next() {
                    let bytes = percent_decode_str(encoded).collect::<Vec<u8>>();
                    extended = Some(if charset.eq_ignore_ascii_case("utf-8") {
                        String::from_utf8_lossy(&bytes).into_owned()
                    } else {
                        // ISO-8859-1 : chaque octet est un point de code.
                        bytes.iter().map(|&byte| char::from(byte)).collect()
                    });
                }
            }
            "filename" => {
                let unquoted = value
                    .strip_prefix('"')
                    .and_then(|rest| rest.strip_suffix('"'))
                    .map(|inner| inner.replace("\\\"", "\"").replace("\\\\", "\\"))
                    .unwrap_or_else(|| value.to_owned());
                plain = Some(unquoted);
            }
            _ => {}
        }
    }
    extended.or(plain).filter(|name| !name.trim().is_empty())
}

/// Coupe aux `;` qui ne sont pas entre guillemets.
fn split_parameters(header: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, character) in header.char_indices() {
        match character {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                parts.push(&header[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&header[start..]);
    parts
}

fn extension_for(content_type: &str) -> Option<&'static str> {
    let essence = content_type.split(';').next()?.trim().to_ascii_lowercase();
    Some(match essence.as_str() {
        "application/pdf" => "pdf",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-7z-compressed" => "7z",
        "application/vnd.rar" | "application/x-rar-compressed" => "rar",
        "application/x-msdownload" | "application/vnd.microsoft.portable-executable" => "exe",
        "application/x-msi" => "msi",
        "application/epub+zip" => "epub",
        "text/csv" => "csv",
        "text/plain" => "txt",
        "application/json" => "json",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "text/html" => "html",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "audio/mpeg" => "mp3",
        "video/mp4" => "mp4",
        _ => return None,
    })
}

/// Nom sans danger sous Windows comme sous Linux : ni dossier, ni caractère
/// interdit, ni nom réservé (CON, NUL…), ni point ou espace final.
pub fn sanitize(raw: &str) -> String {
    // Seul le dernier élément d'un chemin compte (« ../../x » → « x »).
    let raw = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut name: String = raw
        .chars()
        .map(|character| match character {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            character if character.is_control() => '_',
            character => character,
        })
        .collect();
    name = name
        .trim()
        .trim_end_matches(['.', ' '])
        .trim_start_matches('.')
        .to_owned();
    if name.chars().count() > MAX_NAME {
        let (stem, extension) = split_extension(&name);
        let keep = MAX_NAME.saturating_sub(extension.chars().count());
        name = stem.chars().take(keep).collect::<String>() + extension;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        name.insert(0, '_');
    }
    name
}

/// « archive.tar.gz » → (« archive », « .tar.gz ») ; « notes » → (« notes », « »).
fn split_extension(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for compound in COMPOUND_EXTENSIONS {
        if lower.ends_with(compound) && name.len() > compound.len() {
            let cut = name.len() - compound.len();
            return name.split_at(cut);
        }
    }
    match name.rfind('.') {
        Some(cut) if cut > 0 => name.split_at(cut),
        _ => (name, ""),
    }
}

/// Le fichier en cours qui correspond à un nom final.
pub fn part_path(path: &Path) -> PathBuf {
    let mut part = path.as_os_str().to_owned();
    part.push(PART_SUFFIX);
    PathBuf::from(part)
}

/// Est-ce un fichier en cours de Veloquin (`*.veloquin.part`) ?
pub fn is_part(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().ends_with(PART_SUFFIX))
}

/// Nom final qui correspond à un fichier en cours.
pub fn final_of_part(part: &Path) -> Option<PathBuf> {
    let name = part.file_name()?.to_str()?;
    let stem = name
        .strip_suffix(PART_SUFFIX)
        .filter(|stem| !stem.is_empty())?;
    Some(part.with_file_name(stem))
}

/// Candidats successifs : « a.zip », « a (1).zip », « a (2).zip »…
pub fn candidate(dir: &Path, name: &str, index: u32) -> PathBuf {
    if index == 0 {
        return dir.join(name);
    }
    let (stem, extension) = split_extension(name);
    dir.join(format!("{stem} ({index}){extension}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn extensions_de_telechargement() {
        assert!(looks_like_download(&url(
            "https://exemple.fr/fichiers/setup.EXE"
        )));
        assert!(looks_like_download(&url(
            "https://exemple.fr/a/archive.tar.gz?x=1"
        )));
        assert!(looks_like_download(&url(
            "https://exemple.fr/doc%20final.pdf"
        )));
        assert!(!looks_like_download(&url("https://exemple.fr/page.html")));
        assert!(!looks_like_download(&url("https://exemple.fr/")));
        assert!(!looks_like_download(&url("https://exemple.fr/.zip")));
        assert!(!looks_like_download(&url("file:///tmp/a.zip")));
    }

    #[test]
    fn nom_depuis_l_en_tete() {
        let page = url("https://exemple.fr/telecharger?id=4");
        assert_eq!(
            file_name(
                Some("attachment; filename=\"rapport 2026.pdf\""),
                &page,
                None
            ),
            "rapport 2026.pdf"
        );
        assert_eq!(
            file_name(
                Some("attachment; filename=\"a.pdf\"; filename*=UTF-8''r%C3%A9sum%C3%A9.pdf"),
                &page,
                None
            ),
            "résumé.pdf"
        );
        assert_eq!(
            file_name(Some("attachment; filename=\"x;y.zip\""), &page, None),
            "x;y.zip"
        );
        assert_eq!(
            file_name(
                Some("attachment; filename=\"../../etc/passwd\""),
                &page,
                None
            ),
            "passwd"
        );
    }

    #[test]
    fn nom_depuis_l_adresse() {
        assert_eq!(
            file_name(None, &url("https://exemple.fr/d/mon%20fichier.zip"), None),
            "mon fichier.zip"
        );
        assert_eq!(
            file_name(
                None,
                &url("https://exemple.fr/get"),
                Some("application/pdf")
            ),
            "get.pdf"
        );
        assert_eq!(
            file_name(None, &url("https://exemple.fr/"), None),
            "download"
        );
    }

    #[test]
    fn noms_interdits() {
        assert_eq!(sanitize("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(sanitize("CON.txt"), "_CON.txt");
        assert_eq!(sanitize("com1"), "_com1");
        assert_eq!(sanitize("computer.txt"), "computer.txt");
        assert_eq!(sanitize(" .cache. "), "cache");
        assert_eq!(sanitize(&"é".repeat(300)).chars().count(), MAX_NAME);
    }

    #[test]
    fn candidats_numerotes() {
        let dir = Path::new("/d");
        assert_eq!(candidate(dir, "a.tar.gz", 2), Path::new("/d/a (2).tar.gz"));
        assert_eq!(candidate(dir, "notes", 1), Path::new("/d/notes (1)"));
        assert_eq!(candidate(dir, "a.zip", 0), Path::new("/d/a.zip"));
        assert_eq!(
            part_path(Path::new("/d/a.zip")),
            Path::new("/d/a.zip.veloquin.part")
        );
    }
}
