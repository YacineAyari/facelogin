//! Liaison avec le moteur : un processus séparé, seul à accéder à la caméra. Il décrit chaque image et ne décide rien.
//! Il ne reçoit ni le profil, ni la clé, ni le mot de passe. Tout ce qu'il envoie est vérifié ici.

use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use facelogin_commun as sys;
use serde_json::{json, Value};

use crate::store::{is_unit, Face, DIM};
use crate::{refuse, Res};

const MAX_LINE: usize = 64 * 1024;
/// Délai laissé au moteur pour charger ses modèles, au démarrage du PC.
const START: Duration = Duration::from_secs(12);
/// Silence maximal avant de le considérer en panne.
const SILENCE: Duration = Duration::from_secs(8);

/// Visage exploitable sur une image.
#[derive(Clone)]
pub struct Observation {
    /// Vecteur du visage, de longueur 1.
    pub v: Face,
    /// Rotation de la tête.
    pub yaw: f64,
    /// Ouverture de chaque œil et inclinaison de la tête ; `None` si les points ne sont pas fiables.
    pub gaze: Option<([f64; 2], f64)>,
    /// Contraste de la pupille.
    pub pupil: f64,
    /// Luminosité des côtés du visage.
    pub edge: f64,
    /// Part de l'image trop blanche.
    pub sat: f64,
    /// Contraste du visage.
    pub contrast: f64,
}

/// Ce que le moteur a vu sur une image éclairée.
#[derive(Clone, Default)]
pub struct Frame {
    /// Consigne de cadrage, vide si tout va bien.
    pub hint: String,
    /// Position du visage : centre et largeur, en part de l'image.
    pub framing: Option<[f64; 3]>,
    /// Mesures, si le visage est exploitable.
    pub face: Option<Observation>,
}

/// Fin d'un flux d'images.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Durée écoulée, ou arrêt demandé.
    Over,
    /// Clapet fermé ou objectif couvert.
    Blocked,
}

/// Images d'une session de caméra. La caméra s'éteint quand la valeur est détruite.
pub trait Frames {
    /// Image suivante, ou la fin. Rend la main rapidement si `stop` le demande.
    fn next(&mut self, stop: &dyn Fn() -> bool) -> Res<Result<Frame, End>>;
}

/// De quoi allumer la caméra.
pub trait Engine: Sync {
    /// Allume la caméra pour `seconds` secondes au plus.
    fn open(&self, seconds: u64, stop: &dyn Fn() -> bool) -> Res<Box<dyn Frames>>;
}

fn number(v: &Value, key: &str) -> Option<f64> {
    v.get(key)?.as_f64().filter(|n| n.is_finite())
}

fn numbers<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let list: Option<Vec<f64>> = v.as_array()?.iter().map(Value::as_f64).collect();
    list?.try_into().ok()
}

impl Observation {
    /// Lit et vérifie les mesures d'un visage.
    pub fn parse(v: &Value) -> Option<Self> {
        let face = numbers::<DIM>(v.get("v")?)?.map(|x| x as f32);
        let gaze = match v.get("yeux")? {
            Value::Null => None,
            eyes => Some((numbers::<2>(eyes)?, number(v, "haut")?)),
        };
        is_unit(&face).then_some(Self {
            v: face,
            yaw: number(v, "lacet")?,
            gaze,
            pupil: number(v, "pupille")?,
            edge: number(v, "cotes")?,
            sat: number(v, "sature")?,
            contrast: number(v, "contraste")?,
        })
    }
}

impl Frame {
    /// Lit et vérifie la description d'une image.
    pub fn parse(v: &Value) -> Option<Self> {
        let hint = v.get("consigne")?.as_str()?;
        let framing = match v.get("cadre")? {
            Value::Null => None,
            place => Some(numbers(place)?),
        };
        let face = match v.get("visage")? {
            Value::Null => None,
            face => Some(Observation::parse(face)?),
        };
        (hint.len() <= 200).then(|| Self { hint: hint.into(), framing, face })
    }
}

/// Moteur joint par une socket locale.
pub struct Remote {
    /// Socket du moteur.
    pub path: PathBuf,
    /// Compte sous lequel il doit tourner.
    pub user: OsString,
}

struct Link {
    socket: UnixStream,
    data: Vec<u8>,
}

impl Engine for Remote {
    fn open(&self, seconds: u64, stop: &dyn Fn() -> bool) -> Res<Box<dyn Frames>> {
        let end = Instant::now() + START;
        let socket = loop {
            match UnixStream::connect(&self.path) {
                Ok(socket) => break socket,
                Err(_) if Instant::now() < end && !stop() => thread::sleep(Duration::from_millis(100)),
                Err(e) => {
                    crate::log(&format!("moteur injoignable : {e}"));
                    return refuse("moteur de reconnaissance indisponible");
                }
            }
        };
        if sys::uid_of(&self.user).ok() != Some(sys::peer_uid(&socket)?) {
            return refuse("moteur de reconnaissance non reconnu");
        }
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        (&socket).write_all(format!("{}\n", json!({ "secondes": seconds })).as_bytes())?;
        Ok(Box::new(Link { socket, data: Vec::new() }))
    }
}

impl Frames for Link {
    fn next(&mut self, stop: &dyn Fn() -> bool) -> Res<Result<Frame, End>> {
        let end = Instant::now() + SILENCE;
        let mut part = [0; 4096];
        loop {
            if let Some(at) = self.data.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.data.drain(..=at).collect();
                let message: Value = serde_json::from_slice(&line).map_err(|_| "réponse du moteur illisible")?;
                return match message.get("fin").and_then(Value::as_str) {
                    Some("masquee") => Ok(Err(End::Blocked)),
                    Some("finie") => Ok(Err(End::Over)),
                    Some(_) => refuse(message.get("motif").and_then(Value::as_str).unwrap_or("panne du moteur")),
                    None => Ok(Ok(Frame::parse(&message).ok_or("réponse du moteur illisible")?)),
                };
            }
            if stop() {
                return Ok(Err(End::Over));
            }
            if self.data.len() > MAX_LINE || Instant::now() > end {
                return refuse("le moteur de reconnaissance ne répond plus");
            }
            match self.socket.read(&mut part) {
                Ok(0) => return refuse("moteur de reconnaissance interrompu"),
                Ok(n) => self.data.extend_from_slice(part.get(..n).unwrap_or_default()),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}
