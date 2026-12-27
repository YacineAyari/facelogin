//! Service de Facelogin. Il répond oui ou non sur une socket locale, garde les données chiffrées et prend toutes les
//! décisions. Il n'accède pas à la caméra : un processus séparé, sans accès aux données, décrit ce qu'elle voit.
#![forbid(unsafe_code)]

pub mod engine;
pub mod judge;
pub mod npz;
pub mod store;

use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{cell::RefCell, fs};

use facelogin_commun as sys;
use serde_json::{json, Value};
use zeroize::{Zeroize, Zeroizing};

use engine::Engine;
use judge::{median, recognise, FLAT, FLAT_FRAMES, N_MATCH};
use store::{Face, Profile, Store, MAX_FAILS};

const MAX_REQUEST: usize = 256 * 1024;
/// Durée maximale d'une recherche, en secondes.
const MAX_WAIT: i64 = 60;
const ADMIN: [&str; 11] =
    ["enroll", "improve", "import", "delete", "reset", "test", "login", "store", "login-on", "login-off", "lock-on"];

/// Demande refusée, avec le motif donné au client.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused(pub String);

/// Résultat d'une demande.
pub type Res<T> = Result<T, Refused>;

/// Refuse avec ce motif.
pub fn refuse<T>(reason: &str) -> Res<T> {
    Err(reason.into())
}

impl From<&str> for Refused {
    fn from(reason: &str) -> Self {
        Self(reason.into())
    }
}

impl From<io::Error> for Refused {
    fn from(e: io::Error) -> Self {
        log(&format!("erreur: {e}"));
        "erreur interne".into()
    }
}

/// Écrit une ligne dans le journal du système. Jamais de score, de vecteur ni de mot de passe.
pub fn log(line: &str) {
    let _ = writeln!(io::stdout().lock(), "{line}");
}

#[derive(Default)]
struct Running {
    /// Compte et demande d'arrêt de la recherche en cours.
    current: Option<(u32, Arc<AtomicBool>)>,
}

/// Une seule recherche à la fois ; elle peut être interrompue depuis une autre connexion.
#[derive(Default)]
struct Scan {
    running: Mutex<Running>,
    free: Condvar,
}

struct Hold<'a> {
    scan: &'a Scan,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        self.scan.lock().current = None;
        self.scan.free.notify_one();
    }
}

impl Scan {
    fn lock(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sans compte : toute recherche. Avec un compte : seulement la sienne.
    fn cancel(&self, uid: Option<u32>) {
        if let Some((owner, cancelled)) = &self.lock().current {
            if uid.is_none() || uid == Some(*owner) {
                cancelled.store(true, Ordering::Relaxed);
            }
        }
    }

    fn hold(&self, uid: u32) -> Res<Hold<'_>> {
        let wait = self.free.wait_timeout_while(self.lock(), Duration::from_secs(3), |r| r.current.is_some());
        let (mut running, _) = wait.unwrap_or_else(PoisonError::into_inner);
        if running.current.is_some() {
            return refuse("caméra déjà utilisée par une autre recherche");
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        running.current = Some((uid, Arc::clone(&cancelled)));
        Ok(Hold { scan: self, cancelled })
    }
}

/// L'écran de connexion peut seulement interrompre une recherche. GDM 50 crée son utilisateur à la volée.
fn is_greeter(uid: u32) -> bool {
    let name = sys::name_of(uid).unwrap_or_default();
    uid != 0
        && match name.strip_prefix("gdm-greeter") {
            Some("") => true,
            Some(rest) => {
                rest.strip_prefix('-').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            }
            None => name == "gdm",
        }
}

/// État du service.
pub struct Service<E> {
    /// Données chiffrées.
    pub store: Store,
    /// Caméra et analyse d'image.
    pub engine: E,
    /// Dossier où publier l'état affiché par l'animation.
    pub runtime: PathBuf,
    scan: Scan,
}

/// Client d'une demande : lignes intermédiaires, et départ éventuel.
pub struct Client<'a> {
    /// Envoie une ligne à l'interface.
    pub say: &'a mut dyn FnMut(Value),
    /// Vrai si le client est parti.
    pub gone: &'a dyn Fn() -> bool,
}

fn import(req: &Value) -> Option<Profile> {
    let face = |v: &Value| -> Option<Face> {
        let v: Option<Vec<f32>> = v.as_array()?.iter().map(|x| x.as_f64().map(|x| x as f32)).collect();
        v?.try_into().ok()
    };
    let v: Vec<Face> = req.get("v")?.as_array()?.iter().map(face).collect::<Option<_>>()?;
    Some(Profile { base: v.len(), v, yaw: req.get("yaw")?.as_f64()?, name: None })
}

impl<E: Engine> Service<E> {
    /// Prépare le service.
    pub fn new(store: Store, engine: E, runtime: PathBuf) -> Self {
        Self { store, engine, runtime, scan: Scan::default() }
    }

    /// État public pour l'animation : ni score ni donnée faciale.
    pub fn publish(&self, state: &str, uid: u32) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        let tmp = self.runtime.join(".etat");
        let done = fs::write(&tmp, json!({"etat": state, "uid": uid, "t": now}).to_string())
            .and_then(|()| fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644)))
            .and_then(|()| fs::rename(&tmp, self.runtime.join("etat")));
        if let Err(e) = done {
            log(&format!("erreur: état non publié : {e}"));
        }
    }

    fn search(&self, cmd: &str, uid: u32, peer: u32, wait: Option<i64>, client: &Client) -> Res<Value> {
        let profile = self.store.load(uid)?;
        let secret = if cmd == "login" { Some(self.store.load_secret(uid)?) } else { None };
        let wait = wait.filter(|_| peer == 0).unwrap_or(3).clamp(3, MAX_WAIT).unsigned_abs();
        if peer == 0 {
            self.scan.cancel(None); // une nouvelle demande de GDM remplace une recherche abandonnée
        }
        let hold = self.scan.hold(uid)?;
        let stop = || hold.cancelled.load(Ordering::Relaxed) || (client.gone)();
        let before = self.store.fails(uid)?;
        if cmd != "test" {
            if before >= MAX_FAILS {
                self.publish("bloque", uid);
                return refuse("verrouillé après trop d'échecs, mot de passe requis");
            }
            // Compte l'échec d'avance : couper la connexion ou le service ne l'évite pas.
            self.store.set_fails(uid, before + 1)?;
        }
        let shown = RefCell::new("");
        let mut live = |state| {
            if shown.replace(state) != state {
                self.publish(state, uid);
            }
        };
        live("recherche");
        let r = match recognise(&self.engine, &profile, wait, &stop, &mut live) {
            Ok(r) => r,
            Err(e) => {
                // Caméra ou moteur en panne : ce n'est pas un échec du visage.
                self.publish("cache", uid);
                self.store.set_fails(uid, before)?;
                return Err(e);
            }
        };
        if !r.relief.is_empty() {
            // Deux moyennes sur tout le visage : utiles au réglage, sans donnée faciale.
            let (pupil, edge) = (median(r.relief.iter().map(|x| x.0)), median(r.relief.iter().map(|x| x.1)));
            let (seen, flat) = (r.relief.len(), r.flat);
            log(&format!("relief : pupille={pupil:.2} cotes={edge:.2} images={seen} refusees={flat}"));
        }
        let flat = !r.ok && r.flat >= FLAT_FRAMES;
        let away = !r.ok && !flat && r.known >= N_MATCH;
        let stranger = flat || !r.ok && !away && r.unknown >= N_MATCH;
        let state = match () {
            () if r.ok => "ok",
            () if r.blocked => "cache",
            () if r.stopped => "annule",
            () if stranger => "echec",
            () if away && wait <= 3 => "regard",
            () => "absent",
        };
        self.publish(state, uid);
        if cmd == "test" {
            let score = |x: f64| (!r.scores.is_empty()).then_some((x * 1000.0).round() / 1000.0);
            let best = r.scores.iter().copied().fold(f64::MIN, f64::max);
            return Ok(json!({"ok": r.ok, "regard_absent": away, "images": r.seen,
                             "score_med": score(median(r.scores.iter().copied())), "score_max": score(best)}));
        }
        if r.ok {
            self.store.set_fails(uid, 0)?;
            return Ok(match secret {
                Some(secret) => json!({"ok": true, "secret": secret.as_str()}),
                None => json!({"ok": true, "reason": ""}),
            });
        }
        if !stranger {
            // Personne, ou la bonne personne qui regarde ailleurs ; interrompre n'efface pas un échec.
            self.store.set_fails(uid, before)?;
        }
        let reason = match () {
            () if r.blocked => "caméra masquée ou clapet fermé",
            () if flat => FLAT,
            () if stranger => "visage non reconnu",
            () if r.stopped => "recherche interrompue",
            () if away => "regardez l'écran avec les deux yeux",
            () if !r.framing.is_empty() => &r.framing,
            () => "aucun visage détecté",
        };
        Ok(json!({"ok": false, "reason": reason}))
    }

    /// Traite une demande. `peer` est le compte du client, garanti par le noyau.
    pub fn handle(&self, req: &Value, peer: u32, client: &mut Client) -> Res<Value> {
        let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or_default();
        let uid = req.get("uid").and_then(Value::as_i64).filter(|uid| (1..1 << 31).contains(uid));
        let uid = uid.and_then(|uid| u32::try_from(uid).ok()).ok_or("uid invalide")?;
        if ADMIN.contains(&cmd) && peer != 0 {
            return refuse("réservé à root");
        }
        if cmd == "cancel" && (peer == 0 || peer == uid || is_greeter(peer)) {
            self.scan.cancel(Some(uid));
            return Ok(json!({"ok": true}));
        }
        if peer != 0 && peer != uid {
            return refuse("accès refusé");
        }
        let store = &self.store;
        store.drop_foreign(uid)?;
        if cmd == "verify" && req.get("lock") == Some(&Value::Bool(true)) && !store.lock_enabled(uid) {
            return refuse("désactivé pour ce compte");
        }
        match cmd {
            "verify" | "test" | "login" => {
                return self.search(cmd, uid, peer, req.get("wait").and_then(Value::as_i64), client)
            }
            "status" => {
                return Ok(json!({"ok": true, "enrolled": store.enrolled(uid), "fails": store.fails(uid)?,
                                 "max": MAX_FAILS, "login": store.login_enabled(uid), "lock": store.lock_enabled(uid),
                                 "secret": store.has_secret(uid)}));
            }
            "enroll" | "improve" => {
                let old = if cmd == "improve" { Some(store.load(uid)?) } else { None };
                let profile = {
                    let hold = self.scan.hold(uid)?;
                    let stop = || hold.cancelled.load(Ordering::Relaxed) || (client.gone)();
                    match &old {
                        Some(old) => judge::improve(&self.engine, old, client.say, &stop)?,
                        None => judge::enroll(&self.engine, client.say, &stop)?,
                    }
                };
                store.save(uid, &profile)?;
                if old.is_none() {
                    store.set_fails(uid, 0)?;
                }
            }
            "import" => {
                store.save(uid, &import(req).ok_or("profil invalide")?)?;
                store.set_fails(uid, 0)?;
            }
            "store" => store.save_secret(uid, req.get("secret").and_then(Value::as_str))?,
            "login-on" | "login-off" => store.set_login(uid, cmd == "login-on")?,
            // Couper son propre visage ne demande pas de droits.
            "lock-on" | "lock-off" => store.set_lock(uid, cmd == "lock-on")?,
            "delete" => store.delete(uid)?,
            "reset" => store.set_fails(uid, 0)?,
            _ => return refuse("commande inconnue"),
        }
        Ok(json!({"ok": true}))
    }

    /// Répond à un client.
    pub fn serve(&self, socket: &UnixStream) {
        let mut names = (String::from("?"), String::from("?"));
        let (peer, mut answer) = match self.answer(socket, &mut names) {
            (peer, Ok(answer)) => (peer, answer),
            (peer, Err(Refused(reason))) => (peer, json!({"ok": false, "reason": reason})),
        };
        if names.0 != "status" {
            let ok = if answer.get("ok") == Some(&Value::Bool(true)) { "True" } else { "False" };
            let reason = answer.get("reason").and_then(Value::as_str).unwrap_or_default();
            let (cmd, uid) = (names.0.escape_debug(), names.1.escape_debug());
            log(&format!("cmd='{cmd}' uid='{uid}' peer={peer} ok={ok} motif='{reason}'"));
        }
        let _ = send(socket, &answer);
        if let Some(Value::String(secret)) = answer.get_mut("secret") {
            secret.zeroize();
        }
    }

    fn answer(&self, socket: &UnixStream, names: &mut (String, String)) -> (i64, Res<Value>) {
        let peer = match sys::peer_uid(socket) {
            Ok(peer) => peer,
            Err(e) => return (-1, Err(e.into())),
        };
        let result = read_request(socket).and_then(|mut req| {
            let text = |key, max| match req.get(key) {
                Some(Value::String(s)) => s.chars().take(max).collect(),
                Some(v) => v.to_string().chars().take(max).collect(),
                None => String::from("None"),
            };
            *names = (text("cmd", 20), text("uid", 12));
            let mut say = |line| drop(send(socket, &line));
            let result = self.handle(&req, peer, &mut Client { say: &mut say, gone: &|| sys::hung_up(socket) });
            if let Some(Value::String(secret)) = req.get_mut("secret") {
                secret.zeroize();
            }
            result
        });
        (peer.into(), result)
    }
}

fn send(mut socket: &UnixStream, message: &Value) -> io::Result<()> {
    let mut line = Zeroizing::new(message.to_string());
    line.push('\n');
    socket.write_all(line.as_bytes())
}

/// Lit une demande : une seule ligne JSON, reçue en 3 secondes au plus.
fn read_request(mut socket: &UnixStream) -> Res<Value> {
    let end = Instant::now() + Duration::from_secs(3);
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    let (mut data, mut part) = (Zeroizing::new(Vec::with_capacity(8192)), Zeroizing::new([0; 8192]));
    while data.last() != Some(&b'\n') {
        match socket.read(part.as_mut_slice()) {
            Ok(n) if n > 0 && data.len() + n <= MAX_REQUEST && Instant::now() < end => {
                data.extend_from_slice(part.get(..n).unwrap_or_default());
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            _ => return refuse("requête invalide"),
        }
    }
    match serde_json::from_slice(&data) {
        Ok(req @ Value::Object(_)) => Ok(req),
        _ => refuse("requête invalide"),
    }
}
