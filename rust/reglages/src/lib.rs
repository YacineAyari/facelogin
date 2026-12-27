//! Réglages de Facelogin. Cette application n'a aucun droit particulier : les actions sensibles passent par `pkexec`,
//! qui demande le mot de passe administrateur, et le service vérifie lui-même chaque demande.
#![forbid(unsafe_code)]

mod draw;
mod guide;
mod window;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub use draw::Mood;
pub use guide::Guide;
use serde_json::{json, Value};
pub use window::Window;

/// Ce dont l'application se sert sur l'ordinateur. Les essais fournissent des remplaçants.
pub struct Tools {
    /// Commande `facelogin-ctl`.
    pub ctl: String,
    /// Réglage de l'écran de verrouillage.
    pub lock: String,
    /// Réglage de la connexion au démarrage.
    pub boot: String,
    /// Programme qui demande les droits administrateur, vide pour s'en passer.
    pub root: Vec<String>,
    /// Pose une question au service.
    pub ask: fn(&'static str) -> Option<Value>,
    /// Vrai si le visage est actif dans GDM.
    pub lock_enabled: fn() -> bool,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            ctl: "/usr/local/bin/facelogin-ctl".into(),
            lock: "/usr/local/sbin/facelogin-verrouillage".into(),
            boot: "/usr/local/sbin/facelogin-connexion".into(),
            root: vec!["pkexec".into()],
            ask,
            lock_enabled: || {
                let file = std::fs::read_to_string("/etc/pam.d/gdm-password");
                file.is_ok_and(|text| text.contains("# >>> facelogin"))
            },
        }
    }
}

/// Demande au service pour le compte actuel. `None` s'il ne répond pas.
fn ask(command: &'static str) -> Option<Value> {
    let mut socket = UnixStream::connect("/run/facelogin/socket").ok()?;
    socket.set_read_timeout(Some(Duration::from_secs(20))).ok()?;
    let request = json!({ "cmd": command, "uid": facelogin_commun::own_uid() });
    socket.write_all(format!("{request}\n").as_bytes()).ok()?;
    let mut line = String::new();
    BufReader::new(socket.take(64 * 1024)).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

fn accepted(answer: Option<&Value>) -> bool {
    flag(answer, "ok")
}

fn flag(answer: Option<&Value>, key: &str) -> bool {
    answer.and_then(|a| a.get(key)).and_then(Value::as_bool).unwrap_or(false)
}

/// Première lettre en majuscule.
fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}
