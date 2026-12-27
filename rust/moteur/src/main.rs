//! Lancement du moteur par systemd. Une demande : `{"secondes": N}`. Réponse : une ligne par image éclairée, puis la fin.
#![forbid(unsafe_code)]

use std::error::Error;
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use std::{env, fs, thread};

use facelogin_commun as sys;
use facelogin_moteur::analyse::Analyst;
use facelogin_moteur::camera::{detect, select, Camera, End};
use serde_json::{json, Value};

const MAX_SECONDS: u64 = 180;

fn log(message: &str) {
    // Le journal peut être fermé : ce n'est pas une raison de s'arrêter.
    let _ = writeln!(io::stdout(), "{message}");
}

fn send(mut socket: &UnixStream, message: &Value) -> io::Result<()> {
    socket.write_all(format!("{message}\n").as_bytes())
}

/// Durée demandée par le service.
fn seconds(socket: &UnixStream) -> Result<u64, Box<dyn Error>> {
    let mut line = Vec::new();
    for byte in socket.take(200).bytes() {
        match byte? {
            b'\n' => break,
            byte => line.push(byte),
        }
    }
    let request: Value = serde_json::from_slice(&line)?;
    let seconds = request.get("secondes").and_then(Value::as_u64).filter(|n| (1..=MAX_SECONDS).contains(n));
    seconds.ok_or_else(|| "durée invalide".into())
}

fn watch(socket: &UnixStream, analyst: &mut Analyst, root: &Path, seconds: u64) -> io::Result<End> {
    let Some(choice) = select(root) else { return Ok(End::Broken("aucune caméra infrarouge compatible")) };
    let [w, h] = choice.size.map(|n| n as usize);
    analyst.prepare(w, h)?;
    let mut camera = match Camera::open(&choice, Duration::from_secs(seconds)) {
        Ok(camera) => camera,
        Err(e) => {
            log(&format!("caméra : {e}"));
            return Ok(End::Broken("caméra infrarouge inaccessible"));
        }
    };
    let stop = || sys::hung_up(socket);
    loop {
        match camera.next(&stop) {
            Ok(image) => send(socket, &analyst.analyse(&image)?.message())?,
            Err(end) => return Ok(end),
        }
    }
}

fn serve(socket: &UnixStream, analyst: &mut Analyst, root: &Path, client: u32) -> Result<(), Box<dyn Error>> {
    let uid = sys::peer_uid(socket)?;
    if uid != client {
        log(&format!("client refusé : uid={uid}"));
        return Ok(());
    }
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    let seconds = seconds(socket)?;
    let end = match watch(socket, analyst, root, seconds)? {
        End::Over => json!({ "fin": "finie" }),
        End::Blocked => json!({ "fin": "masquee" }),
        End::Broken(reason) => json!({ "fin": "panne", "motif": reason }),
    };
    Ok(send(socket, &end)?)
}

fn run() -> Result<(), Box<dyn Error>> {
    sys::protect_memory();
    sys::private_files();
    let or = |name: &str, default: &str| env::var_os(name).unwrap_or_else(|| default.into());
    let root = PathBuf::from(or("FACELOGIN_RACINE", "/opt/facelogin"));
    let client = sys::uid_of(&or("SERVICE_COMPTE", "facelogin"))?;
    let threads = thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let mut analyst = Analyst::load(&root.join("models"), threads)?;
    let path = PathBuf::from(env::var_os("RUNTIME_DIRECTORY").ok_or("RUNTIME_DIRECTORY absent")?).join("socket");
    match fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?; // l'accès est contrôlé par le compte du client
    log("prêt");
    loop {
        let (socket, _) = listener.accept()?;
        if let Err(e) = serve(&socket, &mut analyst, &root, client) {
            let gone = e.downcast_ref::<io::Error>().map(io::Error::kind);
            if !matches!(gone, Some(ErrorKind::BrokenPipe | ErrorKind::ConnectionReset)) {
                log(&format!("erreur : {e}"));
            }
        }
    }
}

/// `camera` : écrit la caméra infrarouge trouvée, pour l'installateur.
fn show_camera() -> Result<(), Box<dyn Error>> {
    let mut found = detect().into_iter();
    let first = found.next().ok_or("aucune caméra infrarouge compatible (format GREY)")?;
    log(&first.json().to_string());
    found.for_each(|other| eprintln!("autre caméra possible : {}", other.json()));
    Ok(())
}

/// `essai-camera` : vérifie que la caméra fournit des images infrarouges éclairées, pour l'installateur.
fn try_camera() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(env::var_os("FACELOGIN_RACINE").unwrap_or_else(|| "/opt/facelogin".into()));
    let choice = select(&root).ok_or("aucune caméra infrarouge compatible")?;
    let mut analyst = Analyst::load(&root.join("models"), 4)?;
    let [w, h] = choice.size.map(|n| n as usize);
    analyst.prepare(w, h)?;
    let mut camera = Camera::open(&choice, Duration::from_secs(4))?;
    let (mut lit, mut faces) = (0, 0);
    let end = loop {
        match camera.next(&|| false) {
            Ok(image) => {
                lit += 1;
                faces += u32::from(analyst.analyse(&image)?.framing.is_some());
            }
            Err(end) => break end,
        }
    };
    log(&format!("{} : {lit} images éclairées, visage visible sur {faces}", choice.device.display()));
    if let End::Broken(reason) = end {
        return Err(reason.into());
    }
    if end == End::Blocked || lit < 5 {
        return Err("La caméra ne fournit pas d'image exploitable : ouvrez son clapet et vérifiez que son éclairage \
                    infrarouge s'allume. Sur certains PC, Linux ne l'active pas : voir le projet linux-enable-ir-emitter."
            .into());
    }
    Ok(())
}

fn main() -> ExitCode {
    let action = env::args().nth(1);
    let result = match action.as_deref() {
        None => run(),
        Some("camera") => show_camera(),
        Some("essai-camera") => try_camera(),
        Some(_) => Err("usage : facelogin-moteur [camera|essai-camera]".into()),
    };
    if let (Some(_), Err(e)) = (&action, &result) {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log(&format!("arrêt : {e}"));
            ExitCode::FAILURE
        }
    }
}
