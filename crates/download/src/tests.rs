/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Tests de bout en bout contre un petit serveur HTTP local, qui sait
//! couper la connexion au milieu du fichier et répondre aux `Range`.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicU32;
use std::sync::mpsc;

use super::*;

fn body() -> Vec<u8> {
    (0..300_000u32).map(|index| (index % 251) as u8).collect()
}

#[derive(Clone, Copy)]
enum Mode {
    Normal,
    /// La première réponse s'arrête à la moitié du fichier.
    CutOnce,
    /// Le lien ne marche qu'une fois (404 ensuite), et coupe en route.
    OneShot,
    /// Page HTML « votre téléchargement va commencer ».
    Html,
}

struct Server {
    url: Url,
    requests: Arc<AtomicU32>,
    ranges: Arc<Mutex<Vec<String>>>,
}

fn serve(mode: Mode) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(AtomicU32::new(0));
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let (counter, seen) = (requests.clone(), ranges.clone());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let number = counter.fetch_add(1, Ordering::SeqCst);
            answer(stream, mode, number, &seen);
        }
    });
    Server {
        url: Url::parse(&format!("http://127.0.0.1:{port}/fichiers/archive.tar.gz")).unwrap(),
        requests,
        ranges,
    }
}

fn answer(stream: TcpStream, mode: Mode, number: u32, seen: &Mutex<Vec<String>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut range = None;
    let mut cookie = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("range: bytes=") {
            range = value.trim().trim_end_matches('-').parse::<usize>().ok();
        }
        if lower.starts_with("cookie:") {
            cookie = Some(line.trim().to_owned());
        }
    }
    seen.lock().unwrap().push(format!(
        "{}|{}",
        range.map(|from| from.to_string()).unwrap_or_default(),
        cookie.unwrap_or_default()
    ));
    let mut stream = stream;
    let body = body();
    if matches!(mode, Mode::OneShot) && number > 0 {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    if matches!(mode, Mode::Html) {
        let page = b"<html><script>location.href='/f.zip'</script></html>";
        let _ = stream.write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                page.len()
            )
            .as_bytes(),
        );
        let _ = stream.write_all(page);
        return;
    }
    let from = range.unwrap_or(0);
    let head = if range.is_some() {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\n",
            body.len() - 1,
            body.len()
        )
    } else {
        "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\n".to_owned()
    };
    let _ = stream.write_all(
        format!(
            "{head}Content-Type: application/gzip\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len() - from
        )
        .as_bytes(),
    );
    let cut = matches!(mode, Mode::CutOnce | Mode::OneShot) && number == 0;
    let end = if cut { body.len() / 2 } else { body.len() };
    let _ = stream.write_all(&body[from..end]);
    let _ = stream.flush();
}

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("veloquin-download-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn downloader(dir: &Path) -> (Downloader, mpsc::Receiver<()>) {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (sender, receiver) = mpsc::channel();
    let sender = Mutex::new(sender);
    let downloader = Downloader::with_dir("Veloquin-test", Some(dir.to_owned()), move || {
        let _ = sender.lock().unwrap().send(());
    });
    (downloader, receiver)
}

fn wait_end(downloader: &Downloader, wakes: &mpsc::Receiver<()>) -> Outcome {
    loop {
        wakes
            .recv_timeout(Duration::from_secs(30))
            .expect("pas de fin");
        for notice in downloader.take_notices() {
            if let Notice::Ended(outcome) = notice {
                return outcome;
            }
        }
    }
}

fn request(url: &Url) -> Request {
    Request {
        cookies: Some("session=abc".into()),
        ..Request::new(url.clone())
    }
}

#[test]
fn page_html_rendue_a_l_application() {
    let server = serve(Mode::Html);
    let dir = temp_dir("page");
    let (downloader, wakes) = downloader(&dir);
    downloader.start(Request {
        follow_pages: true,
        ..request(&server.url)
    });
    let page = loop {
        wakes
            .recv_timeout(Duration::from_secs(30))
            .expect("pas de réponse");
        if let Some(Notice::Page(page)) = downloader
            .take_notices()
            .into_iter()
            .find(|notice| matches!(notice, Notice::Page(_)))
        {
            break page;
        }
    };
    assert_eq!(page.url, server.url);
    // Une seule fois : la WebView fantôme enregistrera ce qu'elle trouve.
    assert!(!page.follow_pages);
    assert_eq!(dir.read_dir().unwrap().count(), 0, "page enregistrée");
    for _ in 0..200 {
        if downloader.active() == 0 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(downloader.active(), 0);
    assert_eq!(downloader.progress(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn page_html_demandee_telle_quelle() {
    // Lien `<a download="notes.html">` : la page est voulue comme fichier.
    let server = serve(Mode::Html);
    let dir = temp_dir("page-voulue");
    let (downloader, wakes) = downloader(&dir);
    downloader.start(Request {
        name: Some("notes.html".into()),
        ..request(&server.url)
    });
    let Outcome::Finished { name, path } = wait_end(&downloader, &wakes) else {
        panic!("échec");
    };
    assert_eq!(name, "notes.html");
    assert!(std::fs::read(&path).unwrap().starts_with(b"<html>"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fichier_fabrique_par_la_page() {
    let dir = temp_dir("octets");
    let (downloader, wakes) = downloader(&dir);
    downloader.save_bytes("export:2026.csv", None, b"a;b\n1;2\n".to_vec());
    let Outcome::Finished { name, path } = wait_end(&downloader, &wakes) else {
        panic!("échec");
    };
    assert_eq!(name, "export_2026.csv");
    assert_eq!(std::fs::read(&path).unwrap(), b"a;b\n1;2\n");
    downloader.save_bytes("export:2026.csv", None, b"x".to_vec());
    let Outcome::Finished { name, .. } = wait_end(&downloader, &wakes) else {
        panic!("échec");
    };
    assert_eq!(name, "export_2026 (1).csv");
    downloader.save_bytes("", Some("text/csv;charset=utf-8"), b"y".to_vec());
    let Outcome::Finished { name, .. } = wait_end(&downloader, &wakes) else {
        panic!("échec");
    };
    assert_eq!(name, "download.csv");
    assert!(
        !dir.read_dir()
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().ends_with(PART_SUFFIX))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn telechargement_simple_puis_nom_numerote() {
    let server = serve(Mode::Normal);
    let dir = temp_dir("simple");
    let (downloader, wakes) = downloader(&dir);
    downloader.start(request(&server.url));
    let Outcome::Finished { name, path } = wait_end(&downloader, &wakes) else {
        panic!("échec");
    };
    assert_eq!(name, "archive.tar.gz");
    assert_eq!(std::fs::read(&path).unwrap(), body());
    assert!(server.ranges.lock().unwrap()[0].ends_with("session=abc"));

    downloader.start(request(&server.url));
    let Outcome::Finished { name, .. } = wait_end(&downloader, &wakes) else {
        panic!("échec");
    };
    assert_eq!(name, "archive (1).tar.gz");
    assert_eq!(downloader.progress(), None);
    assert!(
        !dir.read_dir()
            .unwrap()
            .flatten()
            .any(|entry| { entry.file_name().to_string_lossy().ends_with(PART_SUFFIX) })
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reprise_apres_coupure() {
    let server = serve(Mode::CutOnce);
    let dir = temp_dir("reprise");
    let (downloader, wakes) = downloader(&dir);
    downloader.start(request(&server.url));
    let Outcome::Finished { path, .. } = wait_end(&downloader, &wakes) else {
        panic!("échec");
    };
    assert_eq!(std::fs::read(&path).unwrap(), body());
    assert_eq!(server.requests.load(Ordering::SeqCst), 2);
    let second = server.ranges.lock().unwrap()[1].clone();
    assert!(second.starts_with("150000|"), "{second}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lien_a_usage_unique() {
    let server = serve(Mode::OneShot);
    let dir = temp_dir("unique");
    let (downloader, wakes) = downloader(&dir);
    downloader.start(request(&server.url));
    let outcome = wait_end(&downloader, &wakes);
    assert_eq!(
        outcome,
        Outcome::Failed {
            name: "archive.tar.gz".into(),
            reason: Failure::Refused(404)
        }
    );
    assert_eq!(dir.read_dir().unwrap().count(), 0, "fichier inachevé resté");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn restes_effaces_au_demarrage() {
    let dir = temp_dir("restes");
    std::fs::write(dir.join("vieux.zip.veloquin.part"), b"x").unwrap();
    std::fs::write(dir.join("garde.zip.part"), b"x").unwrap();
    let (_downloader, _wakes) = downloader(&dir);
    let names: Vec<_> = dir
        .read_dir()
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["garde.zip.part".to_owned()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn restes_a_nous_seulement() {
    let dir = temp_dir("restes-noms");
    // Plantage pendant un téléchargement : le `.part` et le nom réservé
    // (vide) sont effacés ; un fichier final rempli ne l'est jamais.
    std::fs::write(dir.join("a.zip.veloquin.part"), b"x").unwrap();
    std::fs::write(dir.join("a.zip"), b"").unwrap();
    std::fs::write(dir.join("b.zip.veloquin.part"), b"x").unwrap();
    std::fs::write(dir.join("b.zip"), b"contenu").unwrap();
    std::fs::write(dir.join("vide.txt"), b"").unwrap();
    let (_downloader, _wakes) = downloader(&dir);
    let mut names: Vec<_> = dir
        .read_dir()
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["b.zip".to_owned(), "vide.txt".to_owned()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fermeture_en_plein_telechargement() {
    let server = serve(Mode::CutOnce);
    let dir = temp_dir("fermeture");
    std::fs::write(dir.join("autre.txt"), b"a moi").unwrap();
    let (downloader, _wakes) = downloader(&dir);
    downloader.start(request(&server.url));
    // Attend que le fichier en cours existe (coupure à mi-fichier, puis
    // une pause avant la reprise).
    let part = dir.join("archive.tar.gz.veloquin.part");
    for _ in 0..200 {
        if part.exists() && downloader.progress().is_some_and(|p| p.received > 0) {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(part.exists());
    assert!(dir.join("archive.tar.gz").exists(), "nom non réservé");
    downloader.shutdown(Duration::from_secs(5));
    let names: Vec<_> = dir
        .read_dir()
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["autre.txt".to_owned()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nom_rempli_pendant_le_telechargement() {
    let server = serve(Mode::CutOnce);
    let dir = temp_dir("rempli");
    let (downloader, wakes) = downloader(&dir);
    downloader.start(request(&server.url));
    let reserved = dir.join("archive.tar.gz");
    for _ in 0..200 {
        if reserved.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    // Quelqu'un d'autre écrit à ce nom pendant la coupure : jamais écrasé.
    std::fs::write(&reserved, b"autre").unwrap();
    let Outcome::Finished { name, path } = wait_end(&downloader, &wakes) else {
        panic!("échec");
    };
    assert_eq!(name, "archive (1).tar.gz");
    assert_eq!(std::fs::read(&path).unwrap(), body());
    assert_eq!(std::fs::read(&reserved).unwrap(), b"autre");
    let _ = std::fs::remove_dir_all(&dir);
}
