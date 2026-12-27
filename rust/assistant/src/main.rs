//! Assistant PAM (root). Code 0 : visage reconnu ; à la connexion, il écrit aussi le mot de passe descellé.
//! Tout autre code : PAM demande le mot de passe.
#![forbid(unsafe_code)]

use std::error::Error;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use facelogin_commun as sys;
use serde_json::{json, Value};
use zeroize::{Zeroize, Zeroizing};

/// Racine du système. Jamais lue dans l'environnement ; seuls les essais la changent, à la compilation.
const ROOT: &str = match option_env!("FACELOGIN_ESSAI_RACINE") {
    Some(root) => root,
    None => "",
};
/// Secondes de recherche ; taper le mot de passe l'interrompt.
const WAIT: u64 = 60;
/// Longueur maximale du mot de passe. Un octet de plus est lu, pour que le service refuse un mot de passe trop long.
const MAX_SECRET: u64 = 1024;
const MAX_ANSWER: u64 = 64 * 1024;

type Res<T> = Result<T, Box<dyn Error>>;

/// Pose une question au service. `retry` : temps laissé au service pour démarrer.
fn ask(request: Value, timeout: u64, retry: Duration) -> Res<Value> {
    let end = Instant::now() + retry;
    let mut socket = loop {
        match UnixStream::connect(format!("{ROOT}/run/facelogin/socket")) {
            Ok(s) => break s,
            Err(e)
                if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) && Instant::now() <= end =>
            {
                thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(e.into()),
        }
    };
    let timeout = Some(Duration::from_secs(timeout));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    let mut line = Zeroizing::new(request.to_string());
    line.push('\n');
    wipe(request);
    socket.write_all(line.as_bytes())?;
    let mut answer = Zeroizing::new(Vec::with_capacity(4096));
    BufReader::new(socket.take(MAX_ANSWER)).read_until(b'\n', &mut answer)?;
    Ok(serde_json::from_slice(&answer)?)
}

/// Efface le mot de passe d'un message.
fn wipe(mut message: Value) {
    if let Some(Value::String(secret)) = message.get_mut("secret") {
        secret.zeroize();
    }
}

fn is_true(answer: &Value, key: &str) -> bool {
    answer.get(key) == Some(&Value::Bool(true))
}

/// Vrai si l'utilisateur a déjà une session graphique locale verrouillée.
fn locked_session(uid: u32) -> Res<bool> {
    let loginctl = |args: &[&str]| sys::output(&format!("{ROOT}/usr/bin/loginctl"), args, Duration::from_secs(3));
    let uid = uid.to_string();
    for line in loginctl(&["list-sessions", "--no-legend"])?.lines() {
        let Some(id) = line.split_whitespace().next() else { continue };
        let args = ["show-session", id, "-p", "User", "-p", "Class", "-p", "Type", "-p", "Remote", "-p", "LockedHint"];
        let text = loginctl(&args)?;
        let get =
            |key| text.lines().filter_map(|l| l.split_once('=')).filter(|(k, _)| *k == key).last().map(|(_, v)| v);
        if get("User") == Some(&uid)
            && get("Class") == Some("user")
            && get("Remote") == Some("no")
            && get("LockedHint") == Some("yes")
            && matches!(get("Type"), Some("wayland" | "x11"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Capot fermé : la caméra ne voit rien, inutile d'attendre.
fn lid_closed() -> Res<bool> {
    let lids = match fs::read_dir(format!("{ROOT}/proc/acpi/button/lid")) {
        Ok(lids) => lids,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    for lid in lids {
        match fs::read_to_string(lid?.path().join("state")) {
            Ok(state) if state.contains("closed") => return Ok(true),
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(false)
}

/// Le mot de passe vient d'être vérifié par PAM : il arrive sur l'entrée standard.
fn password_accepted(uid: u32) -> Res<bool> {
    ask(json!({"cmd": "reset", "uid": uid}), 8, Duration::ZERO)?;
    let mut input = Zeroizing::new(Vec::with_capacity(MAX_SECRET as usize + 1));
    io::stdin().lock().take(MAX_SECRET + 1).read_to_end(&mut input)?;
    let secret = std::str::from_utf8(&input)?.trim_end_matches('\0');
    if !secret.is_empty() && is_true(&ask(json!({"cmd": "status", "uid": uid}), 8, Duration::ZERO)?, "login") {
        ask(json!({"cmd": "store", "uid": uid, "secret": secret}), 8, Duration::ZERO)?;
    }
    Ok(true)
}

fn unlock(uid: u32) -> Res<bool> {
    let request = json!({"cmd": "verify", "uid": uid, "wait": WAIT, "lock": true});
    Ok(is_true(&ask(request, WAIT + 15, Duration::ZERO)?, "ok"))
}

fn log_in(uid: u32) -> Res<bool> {
    let answer = ask(json!({"cmd": "login", "uid": uid, "wait": WAIT}), WAIT + 15, Duration::from_secs(4))?;
    let secret = answer.get("secret").and_then(Value::as_str).filter(|s| is_true(&answer, "ok") && !s.is_empty());
    let found = secret.is_some();
    if let Some(secret) = secret {
        sys::write_stdout(secret.as_bytes())?; // sans passer par le tampon de la bibliothèque standard
    }
    wipe(answer);
    Ok(found)
}

fn run(mode: &str) -> Res<bool> {
    let var = |name| env::var(name).ok();
    if var("PAM_TYPE").as_deref() != Some("auth") || env::var_os("PAM_RHOST").is_some_and(|h| !h.is_empty()) {
        return Ok(false);
    }
    let user = env::var_os("PAM_USER").ok_or("PAM_USER absent")?;
    let uid = sys::uid_of(&user)?;
    if uid == 0 {
        return Ok(false);
    }
    match mode {
        "mot-de-passe-ok" => return password_accepted(uid),
        "visage" | "test-verrou" | "test-connexion" => {}
        _ => return Ok(false),
    }
    if lid_closed()? {
        return Ok(false);
    }
    if mode == "test-verrou" || (mode == "visage" && locked_session(uid)?) {
        return unlock(uid);
    }
    if mode == "visage" && var("PAM_SERVICE").as_deref() != Some("gdm-password") {
        return Ok(false);
    }
    log_in(uid)
}

fn main() -> ExitCode {
    sys::protect_memory();
    let args: Vec<_> = env::args_os().skip(1).collect();
    let mode = match args.as_slice() {
        [mode] => mode.to_str().unwrap_or_default(),
        _ => "",
    };
    // Une panique donne le code 101, donc un refus elle aussi.
    if matches!(run(mode), Ok(true)) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
