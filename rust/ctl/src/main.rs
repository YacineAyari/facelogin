//! Commande `facelogin-ctl` : transmet une demande au service, qui vérifie lui-même les droits de l'appelant.
#![forbid(unsafe_code)]

use std::env;
use std::error::Error;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use facelogin_commun as sys;
use serde_json::{json, Map, Value};

const USAGE: &str = "usage : facelogin-ctl {verifier|etat|verrouillage-desactiver}\n        \
    sudo facelogin-ctl {enregistrer|ameliorer|supprimer|deverrouiller|tester|verrouillage-activer} [utilisateur]";
/// Attente maximale entre deux messages du service.
const SILENCE: Duration = Duration::from_secs(150);
/// Attente maximale d'une nouvelle demande de l'application.
const IDLE: Duration = Duration::from_secs(180);
const MAX_LINE: u64 = 64 * 1024;

type Res<T> = Result<T, Box<dyn Error>>;

fn command(action: &str) -> Option<&'static str> {
    Some(match action {
        "verifier" => "verify",
        "etat" => "status",
        "enregistrer" => "enroll",
        "ameliorer" => "improve",
        "supprimer" => "delete",
        "deverrouiller" => "reset",
        "tester" => "test",
        "verrouillage-activer" => "lock-on",
        "verrouillage-desactiver" => "lock-off",
        "connexion-activer" => "login-on",
        "connexion-desactiver" => "login-off",
        _ => return None,
    })
}

fn say(line: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}

/// Envoie la demande et rend la réponse finale. Les messages intermédiaires sont affichés au fur et à mesure, tels
/// quels pour l'application (`live`), en clair sinon.
fn call(command: &str, uid: u32, live: bool) -> io::Result<Map<String, Value>> {
    let mut socket = UnixStream::connect("/run/facelogin/socket")?;
    socket.set_read_timeout(Some(SILENCE))?;
    socket.write_all(format!("{}\n", json!({ "cmd": command, "uid": uid })).as_bytes())?;
    let mut lines = BufReader::new(socket);
    loop {
        let mut line = String::new();
        if lines.by_ref().take(MAX_LINE).read_line(&mut line)? == 0 {
            let lost = json!({ "ok": false, "reason": "service interrompu" });
            return Ok(lost.as_object().cloned().unwrap_or_default());
        }
        let message: Map<String, Value> = serde_json::from_str(&line)?;
        if message.contains_key("ok") {
            return Ok(message);
        }
        if live {
            say(line.trim_end())?;
        } else if let Some(info) = message.get("info").and_then(Value::as_str) {
            say(info)?;
        }
    }
}

fn accepted(answer: &Map<String, Value>) -> bool {
    answer.get("ok").and_then(Value::as_bool).unwrap_or(false)
}

/// Pour l'application : enchaîne les captures demandées sur l'entrée standard, sans redemander le mot de passe.
/// S'arrête quand l'application ferme le tube, ou après 3 minutes sans demande.
fn guided(first: &str, uid: u32) -> Res<bool> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if line.map_or(true, |line| send.send(line).is_err()) {
                return;
            }
        }
    });
    let (mut action, mut ok) = (first.to_owned(), false);
    while let Some(command) = command(action.trim()).filter(|c| matches!(*c, "enroll" | "improve")) {
        let (done, reason) = match call(command, uid, true) {
            Ok(answer) => {
                (accepted(&answer), answer.get("reason").and_then(Value::as_str).unwrap_or_default().to_owned())
            }
            Err(e) => (false, format!("service injoignable : {e}")),
        };
        ok = done;
        say(&json!({ "result": { "ok": ok, "reason": reason } }).to_string())?;
        action = receive.recv_timeout(IDLE).unwrap_or_default();
    }
    Ok(ok)
}

/// Valeur affichée ; les scripts attendent `True` et `False`.
fn shown(value: &Value) -> String {
    match value {
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Compte concerné : celui qui est nommé, sinon celui qui a appelé `sudo` ou `pkexec`, sinon le compte actuel.
fn target(name: Option<&String>) -> Res<u32> {
    if let Some(name) = name {
        return sys::uid_of(name.as_ref()).map_err(|_| "utilisateur inconnu".into());
    }
    let caller = ["SUDO_UID", "PKEXEC_UID"].into_iter().filter_map(|v| env::var(v).ok()).find(|v| !v.is_empty());
    match caller {
        Some(uid) => uid.parse().map_err(|_| "compte appelant invalide".into()),
        None => Ok(sys::own_uid()),
    }
}

fn run() -> Res<bool> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let count = args.len();
    args.retain(|a| a != "--direct");
    let live = args.len() < count;
    let (action, name) = match args.as_slice() {
        [action] => (action, None),
        [action, name] => (action, Some(name)),
        _ => return Err(USAGE.into()),
    };
    let command = command(action).ok_or(USAGE)?;
    let uid = target(name)?;
    if live {
        return guided(action, uid);
    }
    let answer = call(command, uid, false).map_err(|e| format!("service injoignable : {e}"))?;
    let ok = accepted(&answer);
    let mut line = String::from(if ok { "OUI" } else { "NON" });
    for (key, value) in answer.iter().filter(|(key, value)| *key != "ok" && value.as_str() != Some("")) {
        line += &format!(" {key}={}", shown(value));
    }
    say(&line)?;
    Ok(ok)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
