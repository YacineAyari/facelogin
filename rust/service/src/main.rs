//! Lancement du service par systemd, qui fournit la clé, les dossiers et l'isolation.
#![forbid(unsafe_code)]

use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::{env, fs, io, thread};

use facelogin_commun as sys;
use facelogind::engine::Remote;
use facelogind::store::Store;
use facelogind::{log, Service};
use zeroize::Zeroizing;

const MAX_CLIENTS: usize = 16;

/// Place occupée par un client, rendue même en cas de panique.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    sys::protect_memory();
    sys::private_files();
    let var = |name: &str| env::var_os(name).ok_or_else(|| format!("{name} absent"));
    let key = Zeroizing::new(fs::read(PathBuf::from(var("CREDENTIALS_DIRECTORY")?).join("facelogin-key"))?);
    let store = Store::new(var("STATE_DIRECTORY")?, &key).ok_or("clé invalide")?;
    let engine = Remote {
        path: env::var_os("MOTEUR_SOCKET").unwrap_or_else(|| "/run/facelogin-moteur/socket".into()).into(),
        user: env::var_os("MOTEUR_COMPTE").unwrap_or_else(|| "facelogin-moteur".into()),
    };
    let runtime = PathBuf::from(var("RUNTIME_DIRECTORY")?);
    let path = runtime.join("socket");
    match fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?; // l'accès est contrôlé par le compte du client
    let service = Arc::new(Service::new(store, engine, runtime));
    service.publish("repos", 0);
    log("prêt");
    let clients = Arc::new(AtomicUsize::new(0));
    loop {
        let (socket, _) = listener.accept()?;
        let full = clients.fetch_add(1, Ordering::AcqRel) >= MAX_CLIENTS;
        let slot = Slot(Arc::clone(&clients));
        if full {
            continue; // `slot` et `socket` sont libérés ici
        }
        let service = Arc::clone(&service);
        // Une panique arrête seulement ce client.
        thread::Builder::new().spawn(move || {
            let _slot = slot;
            service.serve(&socket);
        })?;
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log(&format!("arrêt : {e}"));
            ExitCode::FAILURE
        }
    }
}
