/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Téléchargements.
//!
//! Servo 0.8 n'a aucune API de téléchargement : l'application repère le
//! fichier (voir crates/app), annule ou quitte le chargement de Servo, puis
//! le retélécharge ici avec `reqwest`, avec les cookies du site. Le fichier
//! s'écrit dans le dossier Téléchargements sous un nom temporaire
//! (`nom.veloquin.part`), renommé à la fin. Après une coupure réseau, la
//! suite est redemandée avec l'en-tête HTTP `Range`, sans rien demander à
//! l'utilisateur. Les fichiers inachevés sont effacés à la fermeture (et au
//! démarrage, après un plantage).
//!
//! Chaque téléchargement a son fil ; le résultat est rangé dans une file que
//! l'application relit à chaque tour (`take_outcomes`), après un réveil de
//! la boucle d'événements.

mod name;

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::{self, HeaderMap, HeaderValue};
use url::Url;

pub use name::{PART_SUFFIX, file_name, looks_like_download, sanitize};

/// Pause entre deux reprises après une coupure : 1, 2, 4… jusqu'à 30 s.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Au-delà, une coupure qui dure est un échec.
const GIVE_UP_AFTER: Duration = Duration::from_secs(10 * 60);

/// Intervalle minimal entre deux réveils pour la progression.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// Taille des morceaux lus puis écrits.
const CHUNK: usize = 64 * 1024;

/// Ce qu'il faut pour refaire la requête de la page.
#[derive(Clone, Debug)]
pub struct Request {
    pub url: Url,
    /// En-tête `Cookie` du site, tel que Servo l'enverrait.
    pub cookies: Option<String>,
    pub referrer: Option<Url>,
}

/// Fin d'un téléchargement, pour la fenêtre de fin.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Le fichier est arrivé : nom affiché et chemin complet.
    Finished {
        name: String,
        path: PathBuf,
    },
    Failed {
        name: String,
        reason: Failure,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// Le site refuse de redonner le fichier (lien à usage unique, expiré,
    /// ou réservé à la session de la page) : rien à réessayer.
    Refused(u16),
    /// Autre erreur HTTP.
    Http(u16),
    /// Réseau coupé trop longtemps, ou serveur injoignable.
    Network,
    /// Écriture impossible (disque plein, droits…).
    Disk(String),
    /// Pas de dossier Téléchargements.
    NoFolder,
    /// Le fichier est la réponse d'un formulaire (POST) : le redemander
    /// renverrait le formulaire, on ne le fait pas.
    Form,
}

/// Un téléchargement qui démarre, pour un éventuel message discret.
#[derive(Clone, Debug, PartialEq)]
pub struct Started {
    pub name: String,
}

/// Avancement de tous les téléchargements en cours, pour l'indicateur.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// Nombre de téléchargements en cours.
    pub count: usize,
    pub received: u64,
    /// Taille totale, si elle est connue pour tous.
    pub total: Option<u64>,
    /// Nom du premier fichier en cours.
    pub name: String,
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    received: u64,
    total: Option<u64>,
}

#[derive(Debug)]
pub enum Notice {
    Started(Started),
    Ended(Outcome),
}

struct Shared {
    cancelled: AtomicBool,
    active: AtomicUsize,
    /// Fichiers en cours, à effacer si Veloquin se ferme avant la fin.
    parts: Mutex<HashSet<PathBuf>>,
    notices: Mutex<Vec<Notice>>,
    /// Avancement par téléchargement (clé = numéro du fil).
    progress: Mutex<HashMap<u64, Entry>>,
    next_id: AtomicU64,
}

pub struct Downloader {
    client: Option<Client>,
    dir: Option<PathBuf>,
    shared: Arc<Shared>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Downloader {
    /// `wake` réveille la boucle d'événements quand une notice arrive.
    pub fn new(user_agent: &str, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::with_dir(user_agent, download_dir(), wake)
    }

    pub fn with_dir(
        user_agent: &str,
        dir: Option<PathBuf>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        // `timeout` du client bloquant = délai de chaque opération (envoi,
        // chaque lecture), pas de la durée totale : un gros fichier peut
        // prendre une heure, une connexion muette 30 s déclenche la reprise.
        let client = reqwest::ClientBuilder::new()
            .user_agent(user_agent)
            .no_gzip()
            .connect_timeout(Duration::from_secs(15))
            .tcp_keepalive(Duration::from_secs(20));
        let client = reqwest::blocking::ClientBuilder::from(client)
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| log::error!("client de téléchargement : {error}"))
            .ok();
        if let Some(dir) = &dir {
            clean_leftovers(dir);
        }
        Self {
            client,
            dir,
            shared: Arc::new(Shared {
                cancelled: AtomicBool::new(false),
                active: AtomicUsize::new(0),
                parts: Mutex::new(HashSet::new()),
                notices: Mutex::new(Vec::new()),
                progress: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(0),
            }),
            wake: Arc::new(wake),
        }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Lance le téléchargement dans son propre fil.
    pub fn start(&self, request: Request) {
        let guess = name::file_name(None, &request.url, None);
        let (Some(client), Some(dir)) = (self.client.clone(), self.dir.clone()) else {
            self.push(Notice::Ended(Outcome::Failed {
                name: guess,
                reason: Failure::NoFolder,
            }));
            return;
        };
        log::info!("téléchargement : {}", request.url);
        let shared = self.shared.clone();
        let wake = self.wake.clone();
        shared.active.fetch_add(1, Ordering::SeqCst);
        let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
        shared.progress.lock().unwrap().insert(
            id,
            Entry {
                name: guess.clone(),
                received: 0,
                total: None,
            },
        );
        (self.wake)();
        let spawned = thread::Builder::new()
            .name("téléchargement".into())
            .spawn(move || {
                let job = Job {
                    client,
                    dir,
                    shared: shared.clone(),
                    wake: wake.clone(),
                    request,
                    id,
                    last_wake: std::cell::Cell::new(Instant::now()),
                };
                let outcome = job.run();
                shared.progress.lock().unwrap().remove(&id);
                shared.active.fetch_sub(1, Ordering::SeqCst);
                if let Some(outcome) = outcome {
                    shared.notices.lock().unwrap().push(Notice::Ended(outcome));
                    wake();
                }
            });
        if let Err(error) = spawned {
            self.shared.progress.lock().unwrap().remove(&id);
            self.shared.active.fetch_sub(1, Ordering::SeqCst);
            log::error!("fil de téléchargement : {error}");
            self.push(Notice::Ended(Outcome::Failed {
                name: guess,
                reason: Failure::Disk(error.to_string()),
            }));
        }
    }

    /// Signale un échec repéré avant tout retéléchargement (formulaire, par
    /// exemple), pour qu'il passe par la même fenêtre de fin.
    pub fn report(&self, outcome: Outcome) {
        self.push(Notice::Ended(outcome));
    }

    fn push(&self, notice: Notice) {
        self.shared.notices.lock().unwrap().push(notice);
        (self.wake)();
    }

    /// Notices arrivées depuis le dernier appel, dans l'ordre.
    pub fn take_notices(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.shared.notices.lock().unwrap())
    }

    /// Avancement global, ou `None` si rien n'est en cours.
    pub fn progress(&self) -> Option<Progress> {
        let entries = self.shared.progress.lock().unwrap();
        let first = entries.keys().min().and_then(|id| entries.get(id))?;
        let mut progress = Progress {
            count: entries.len(),
            name: first.name.clone(),
            total: Some(0),
            ..Progress::default()
        };
        for entry in entries.values() {
            progress.received += entry.received;
            progress.total = match (progress.total, entry.total) {
                (Some(sum), Some(total)) => Some(sum + total),
                _ => None,
            };
        }
        Some(progress)
    }

    /// Des téléchargements sont-ils en cours ?
    pub fn active(&self) -> usize {
        self.shared.active.load(Ordering::SeqCst)
    }

    /// Fermeture : arrête les téléchargements et efface les fichiers
    /// inachevés. Attend au plus `patience` que les fils lâchent leurs
    /// fichiers (sous Windows, un fichier ouvert ne s'efface pas).
    pub fn shutdown(&self, patience: Duration) {
        self.shared.cancelled.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + patience;
        while self.active() > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let parts = std::mem::take(&mut *self.shared.parts.lock().unwrap());
        for part in parts {
            match std::fs::remove_file(&part) {
                Ok(()) => log::info!("téléchargement inachevé effacé : {}", part.display()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => log::warn!("{} non effacé : {error}", part.display()),
            }
        }
    }
}

impl Drop for Downloader {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(2));
    }
}

/// Dossier Téléchargements de l'utilisateur.
pub fn download_dir() -> Option<PathBuf> {
    dirs::download_dir().or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
}

/// Efface les `*.veloquin.part` qu'un plantage a laissés.
fn clean_leftovers(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().ends_with(PART_SUFFIX)
            && entry.file_type().is_ok_and(|kind| kind.is_file())
        {
            log::info!("reste d'un téléchargement interrompu effacé : {name:?}");
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

struct Job {
    client: Client,
    dir: PathBuf,
    shared: Arc<Shared>,
    wake: Arc<dyn Fn() + Send + Sync>,
    request: Request,
    id: u64,
    last_wake: std::cell::Cell<Instant>,
}

/// Validateur pour reprendre le même fichier (`If-Range`).
fn validator(response: &Response) -> Option<HeaderValue> {
    let headers = response.headers();
    headers
        .get(header::ETAG)
        .filter(|etag| !etag.as_bytes().starts_with(b"W/"))
        .or_else(|| headers.get(header::LAST_MODIFIED))
        .cloned()
}

/// Valeur d'en-tête en texte. Certains serveurs envoient des noms de
/// fichier en UTF-8 brut ou en Latin-1 : on les accepte quand même.
fn header_text(response: &Response, name: header::HeaderName) -> Option<String> {
    let bytes = response.headers().get(name)?.as_bytes();
    Some(match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|&byte| char::from(byte)).collect(),
    })
}

enum Step {
    Done,
    /// Coupure : reprendre plus loin.
    Interrupted,
    Cancelled,
    Disk(String),
}

impl Job {
    fn cancelled(&self) -> bool {
        self.shared.cancelled.load(Ordering::SeqCst)
    }

    /// Met à jour l'avancement ; réveille l'application au plus toutes les
    /// 250 ms (ou tout de suite si `now`).
    fn report(&self, update: impl FnOnce(&mut Entry), now: bool) {
        if let Some(entry) = self.shared.progress.lock().unwrap().get_mut(&self.id) {
            update(entry);
        }
        if now || self.last_wake.get().elapsed() >= PROGRESS_EVERY {
            self.last_wake.set(Instant::now());
            (self.wake)();
        }
    }

    fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(cookies) = &self.request.cookies
            && let Ok(value) = HeaderValue::from_str(cookies)
        {
            headers.insert(header::COOKIE, value);
        }
        if let Some(referrer) = &self.request.referrer
            && let Ok(value) = HeaderValue::from_str(referrer.as_str())
        {
            headers.insert(header::REFERER, value);
        }
        headers
    }

    fn send(&self, range: Option<(u64, Option<&HeaderValue>)>) -> reqwest::Result<Response> {
        let mut request = self
            .client
            .get(self.request.url.clone())
            .headers(self.headers());
        if let Some((from, validator)) = range {
            request = request.header(header::RANGE, format!("bytes={from}-"));
            if let Some(validator) = validator {
                request = request.header(header::IF_RANGE, validator.clone());
            }
        }
        request.send()
    }

    fn run(self) -> Option<Outcome> {
        let guess = name::file_name(None, &self.request.url, None);
        let fail = |name: String, reason| Some(Outcome::Failed { name, reason });

        // Première réponse : quelques essais si le réseau hoquette.
        let started = Instant::now();
        let mut backoff = Duration::from_secs(1);
        let response = loop {
            if self.cancelled() {
                return None;
            }
            match self.send(None) {
                Ok(response) => break response,
                Err(error) if started.elapsed() < Duration::from_secs(60) => {
                    log::info!("téléchargement, nouvel essai : {error}");
                    thread::sleep(backoff);
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                }
                Err(error) => {
                    log::warn!("téléchargement impossible : {error}");
                    return fail(guess, Failure::Network);
                }
            }
        };
        let status = response.status();
        if !status.is_success() {
            log::warn!("téléchargement refusé : HTTP {status}");
            return fail(guess, failure_for(status));
        }

        let name = name::file_name(
            header_text(&response, header::CONTENT_DISPOSITION).as_deref(),
            response.url(),
            header_text(&response, header::CONTENT_TYPE).as_deref(),
        );
        self.shared
            .notices
            .lock()
            .unwrap()
            .push(Notice::Started(Started { name: name.clone() }));
        let total = response.content_length();
        self.report(
            |entry| {
                entry.name = name.clone();
                entry.total = total;
            },
            true,
        );

        let (path, mut file) = match self.reserve(&name) {
            Ok(reserved) => reserved,
            Err(error) => return fail(name, Failure::Disk(error.to_string())),
        };
        let part = name::part_path(&path);
        let outcome = self.receive(response, &mut file, &name);
        drop(file);
        match outcome {
            Ok(()) => {}
            Err(reason) => {
                let _ = std::fs::remove_file(&part);
                self.shared.parts.lock().unwrap().remove(&part);
                return reason.map(|reason| Outcome::Failed { name, reason });
            }
        }
        // Le nom a pu être pris entre-temps : on renumérote.
        let final_path = if path.exists() {
            match (1..1000)
                .map(|index| name::candidate(&self.dir, &name, index))
                .find(|candidate| !candidate.exists() && !name::part_path(candidate).exists())
            {
                Some(free) => free,
                None => path.clone(),
            }
        } else {
            path.clone()
        };
        let renamed = std::fs::rename(&part, &final_path);
        self.shared.parts.lock().unwrap().remove(&part);
        if let Err(error) = renamed {
            let _ = std::fs::remove_file(&part);
            return fail(name, Failure::Disk(error.to_string()));
        }
        log::info!("téléchargement terminé : {}", final_path.display());
        let shown = final_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or(name);
        Some(Outcome::Finished {
            name: shown,
            path: final_path,
        })
    }

    /// Choisit un nom libre et crée son fichier `.veloquin.part`.
    fn reserve(&self, name: &str) -> io::Result<(PathBuf, File)> {
        std::fs::create_dir_all(&self.dir)?;
        for index in 0..1000 {
            let path = name::candidate(&self.dir, name, index);
            if path.exists() {
                continue;
            }
            let part = name::part_path(&path);
            match OpenOptions::new().write(true).create_new(true).open(&part) {
                Ok(file) => {
                    self.shared.parts.lock().unwrap().insert(part);
                    return Ok((path, file));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("aucun nom libre"))
    }

    /// Reçoit le corps, en reprenant après chaque coupure. `Err(None)` =
    /// annulé à la fermeture (aucun message).
    fn receive(
        &self,
        mut response: Response,
        file: &mut File,
        name: &str,
    ) -> Result<(), Option<Failure>> {
        let total = response.content_length();
        let validator = validator(&response);
        let can_resume = response
            .headers()
            .get(header::ACCEPT_RANGES)
            .is_none_or(|value| value.as_bytes() != b"none");
        let mut written: u64 = 0;
        let mut backoff = Duration::from_secs(1);
        let mut cut_since: Option<Instant> = None;
        loop {
            match self.copy(&mut response, file, &mut written) {
                Step::Done if total.is_none_or(|total| written >= total) => return Ok(()),
                Step::Done | Step::Interrupted => {}
                Step::Cancelled => return Err(None),
                Step::Disk(error) => return Err(Some(Failure::Disk(error))),
            }
            // Coupure : on redemande la suite.
            let since = *cut_since.get_or_insert_with(Instant::now);
            loop {
                if self.cancelled() {
                    return Err(None);
                }
                if since.elapsed() > GIVE_UP_AFTER {
                    log::warn!("{name} : coupure trop longue, abandon");
                    return Err(Some(Failure::Network));
                }
                thread::sleep(backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
                let range = can_resume.then_some((written, validator.as_ref()));
                log::info!("{name} : reprise à l'octet {written}");
                match self.send(range) {
                    Ok(next) if next.status() == StatusCode::PARTIAL_CONTENT && range.is_some() => {
                        response = next;
                        break;
                    }
                    Ok(next) if next.status() == StatusCode::OK => {
                        // Le serveur repart du début (pas de reprise, ou le
                        // fichier a changé) : on vide le fichier.
                        if let Err(error) = file.set_len(0).and_then(|()| {
                            use std::io::Seek;
                            file.seek(io::SeekFrom::Start(0)).map(|_| ())
                        }) {
                            return Err(Some(Failure::Disk(error.to_string())));
                        }
                        written = 0;
                        self.report(|entry| entry.received = 0, true);
                        response = next;
                        break;
                    }
                    Ok(next) if next.status() == StatusCode::RANGE_NOT_SATISFIABLE => {
                        if total.is_some_and(|total| written >= total) {
                            return Ok(());
                        }
                        return Err(Some(Failure::Http(416)));
                    }
                    Ok(next) if next.status().is_client_error() => {
                        return Err(Some(failure_for(next.status())));
                    }
                    Ok(next) => log::info!("{name} : HTTP {}, nouvel essai", next.status()),
                    Err(error) => log::info!("{name} : toujours coupé ({error})"),
                }
            }
            cut_since = None;
            backoff = Duration::from_secs(1);
        }
    }

    fn copy(&self, response: &mut Response, file: &mut File, written: &mut u64) -> Step {
        let mut buffer = vec![0u8; CHUNK];
        loop {
            if self.cancelled() {
                return Step::Cancelled;
            }
            match response.read(&mut buffer) {
                Ok(0) => return Step::Done,
                Ok(count) => {
                    if let Err(error) = file.write_all(&buffer[..count]) {
                        return Step::Disk(error.to_string());
                    }
                    *written += count as u64;
                    let received = *written;
                    self.report(|entry| entry.received = received, false);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    log::info!("coupure après {written} octets : {error}");
                    return Step::Interrupted;
                }
            }
        }
    }
}

fn failure_for(status: StatusCode) -> Failure {
    match status.as_u16() {
        401 | 403 | 404 | 410 => Failure::Refused(status.as_u16()),
        code => Failure::Http(code),
    }
}

#[cfg(test)]
mod tests;
