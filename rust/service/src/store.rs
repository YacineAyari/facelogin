//! Données de chaque compte, dans le dossier d'état du service. Le visage et le mot de passe sont chiffrés
//! (AES-256-GCM) avec une clé scellée par systemd ; le numéro du compte est authentifié avec les données.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use facelogin_commun as sys;
use zeroize::Zeroizing;

use crate::npz::{self, Array};
use crate::{refuse, Res};

/// Échecs consécutifs avant d'exiger le mot de passe.
pub const MAX_FAILS: u32 = 5;
/// Taille d'un vecteur de visage.
pub const DIM: usize = 128;
/// Vecteur d'un visage, de longueur 1.
pub type Face = [f32; DIM];

const NONCE: usize = 12;
const UNREADABLE: &str = "données illisibles : clé changée ou fichier modifié";

/// Visage enregistré.
#[derive(Clone)]
pub struct Profile {
    /// Vecteurs de référence.
    pub v: Vec<Face>,
    /// Rotation habituelle de la tête face à l'écran.
    pub yaw: f64,
    /// Nombre de vecteurs de l'enregistrement initial, jamais remplacés par les améliorations.
    pub base: usize,
    /// Nom du compte à l'enregistrement ; absent des premières versions.
    pub name: Option<String>,
}

/// Vrai si le vecteur est utilisable : valeurs finies et longueur 1.
pub fn is_unit(v: &Face) -> bool {
    let norm = v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
    (norm - 1.0).abs() <= 1.01e-3 // faux aussi si une valeur n'est pas finie
}

impl Profile {
    fn encode(&self, name: &str) -> Option<Vec<u8>> {
        let array = |name: &str, kind: String, shape: Vec<usize>, data| Array { name: name.into(), kind, shape, data };
        let text: Vec<u8> = name.chars().flat_map(|c| u32::from(c).to_le_bytes()).collect();
        // Une chaîne vide occupe un caractère nul, comme avec numpy.
        let text = if text.is_empty() { vec![0; 4] } else { text };
        npz::write(&[
            array(
                "v",
                "<f4".into(),
                vec![self.v.len(), DIM],
                self.v.iter().flatten().flat_map(|x| x.to_le_bytes()).collect(),
            ),
            array("yaw", "<f8".into(), vec![], self.yaw.to_le_bytes().into()),
            array("base", "<i8".into(), vec![], i64::try_from(self.base).ok()?.to_le_bytes().into()),
            array("name", format!("<U{}", text.len() / 4), vec![], text),
        ])
    }

    fn decode(clear: &[u8]) -> Option<Self> {
        let arrays = npz::read(clear)?;
        let get = |name: &str, kind: &str| arrays.iter().find(|a| a.name == name && a.kind.starts_with(kind));
        let v = get("v", "<f4")?;
        let numbers: Vec<f32> =
            v.data.chunks_exact(4).map(|b| b.try_into().map(f32::from_le_bytes)).collect::<Result<_, _>>().ok()?;
        let faces = numbers.chunks_exact(DIM).map(Face::try_from).collect::<Result<Vec<_>, _>>().ok()?;
        let count = faces.len();
        if v.shape != [count, DIM] || v.data.len() != count * DIM * 4 {
            return None;
        }
        let base = match get("base", "<i8") {
            Some(a) => usize::try_from(i64::from_le_bytes(a.data.as_slice().try_into().ok()?)).ok()?,
            None => count,
        };
        let name = get("name", "<U").map(|a| {
            let code = |b: &[u8]| b.try_into().ok().map(u32::from_le_bytes).and_then(char::from_u32);
            a.data.chunks_exact(4).filter_map(code).filter(|c| *c != '\0').collect()
        });
        let yaw = f64::from_le_bytes(get("yaw", "<f8")?.data.as_slice().try_into().ok()?);
        (base <= count).then_some(Self { v: faces, yaw, base, name })
    }
}

/// Accès aux données. Toutes les écritures sont atomiques.
pub struct Store {
    dir: PathBuf,
    aes: Aes256Gcm,
    writing: Mutex<()>,
}

/// `None` si le fichier n'existe pas.
fn existing<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl Store {
    /// Ouvre le dossier d'état. `None` si la clé n'a pas 32 octets.
    pub fn new(dir: impl Into<PathBuf>, key: &[u8]) -> Option<Self> {
        Some(Self { dir: dir.into(), aes: Aes256Gcm::new_from_slice(key).ok()?, writing: Mutex::new(()) })
    }

    fn path(&self, uid: u32, ext: &str) -> PathBuf {
        self.dir.join(format!("{uid}.{ext}"))
    }

    fn exists(&self, uid: u32, ext: &str) -> bool {
        self.path(uid, ext).exists()
    }

    fn write(&self, uid: u32, ext: &str, data: &[u8]) -> io::Result<()> {
        let _guard = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let tmp = self.path(uid, &format!("{ext}.tmp"));
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(tmp, self.path(uid, ext))?;
        File::open(&self.dir)?.sync_all()
    }

    fn remove(&self, uid: u32, ext: &str) -> io::Result<()> {
        existing(fs::remove_file(self.path(uid, ext))).map(drop)
    }

    fn seal(&self, uid: u32, ext: &str, label: &str, clear: &[u8]) -> Res<()> {
        let nonce = sys::random::<NONCE>()?;
        let aad = format!("{label}:{uid}");
        let sealed = self.aes.encrypt(Nonce::from_slice(&nonce), Payload { msg: clear, aad: aad.as_bytes() });
        let sealed = sealed.map_err(|_| "chiffrement impossible")?;
        Ok(self.write(uid, ext, &[nonce.as_slice(), &sealed].concat())?)
    }

    fn unseal(&self, uid: u32, ext: &str, label: &str, absent: &str) -> Res<Zeroizing<Vec<u8>>> {
        let Some(raw) = existing(fs::read(self.path(uid, ext)))? else { return refuse(absent) };
        let aad = format!("{label}:{uid}");
        let (Some(nonce), Some(msg)) = (raw.get(..NONCE), raw.get(NONCE..)) else { return refuse(UNREADABLE) };
        match self.aes.decrypt(Nonce::from_slice(nonce), Payload { msg, aad: aad.as_bytes() }) {
            Ok(clear) => Ok(Zeroizing::new(clear)),
            Err(_) => refuse(UNREADABLE),
        }
    }

    /// Enregistre un visage, avec le nom actuel du compte.
    pub fn save(&self, uid: u32, profile: &Profile) -> Res<()> {
        let count = profile.v.len();
        if !(8..=200).contains(&count) || !profile.yaw.is_finite() || !profile.v.iter().all(is_unit) {
            return refuse("profil invalide");
        }
        let clear = Zeroizing::new(profile.encode(&sys::name_of(uid)?).ok_or("profil invalide")?);
        self.seal(uid, "face", "facelogin-v1", &clear)
    }

    /// Visage du compte.
    pub fn load(&self, uid: u32) -> Res<Profile> {
        let clear = self.unseal(uid, "face", "facelogin-v1", "aucun visage enregistré")?;
        Profile::decode(&clear).map_or_else(|| refuse(UNREADABLE), Ok)
    }

    /// Efface les données d'un ancien compte dont le numéro a été réattribué à un autre.
    pub fn drop_foreign(&self, uid: u32) -> Res<()> {
        let Ok(profile) = self.load(uid) else { return Ok(()) };
        match &profile.name {
            None => self.save(uid, &profile)?, // profil d'une version antérieure
            Some(name) if *name != sys::name_of(uid)? => {
                self.delete(uid)?;
                crate::log(&format!("uid={uid} : données d'un ancien compte effacées"));
            }
            Some(_) => {}
        }
        Ok(())
    }

    /// Vrai si un visage est enregistré.
    pub fn enrolled(&self, uid: u32) -> bool {
        self.exists(uid, "face")
    }

    /// Visage au verrouillage, réglable par chaque compte ; actif par défaut.
    pub fn lock_enabled(&self, uid: u32) -> bool {
        !self.exists(uid, "nolock")
    }

    /// Active ou coupe le visage au verrouillage.
    pub fn set_lock(&self, uid: u32, on: bool) -> Res<()> {
        Ok(if on { self.remove(uid, "nolock") } else { self.write(uid, "nolock", b"1") }?)
    }

    /// Vrai si la connexion par visage est activée : le mot de passe n'est gardé que dans ce cas.
    pub fn login_enabled(&self, uid: u32) -> bool {
        self.exists(uid, "login")
    }

    /// Active la connexion par visage, ou la coupe et efface le mot de passe.
    pub fn set_login(&self, uid: u32, on: bool) -> Res<()> {
        if on {
            return Ok(self.write(uid, "login", b"1")?);
        }
        self.remove(uid, "secret")?;
        Ok(self.remove(uid, "login")?)
    }

    /// Vrai si un mot de passe est mémorisé.
    pub fn has_secret(&self, uid: u32) -> bool {
        self.exists(uid, "secret")
    }

    /// Mémorise le mot de passe de session.
    pub fn save_secret(&self, uid: u32, secret: Option<&str>) -> Res<()> {
        if !self.login_enabled(uid) {
            return refuse("connexion par visage désactivée");
        }
        match secret {
            Some(s) if (1..=1024).contains(&s.len()) && !s.contains('\0') => {
                self.seal(uid, "secret", "facelogin-secret-v1", s.as_bytes())
            }
            _ => refuse("mot de passe invalide"),
        }
    }

    /// Mot de passe de session.
    pub fn load_secret(&self, uid: u32) -> Res<Zeroizing<String>> {
        if !self.login_enabled(uid) {
            return refuse("connexion par visage désactivée");
        }
        let clear = self.unseal(uid, "secret", "facelogin-secret-v1", "mot de passe pas encore mémorisé")?;
        match std::str::from_utf8(&clear) {
            Ok(secret) => Ok(Zeroizing::new(secret.into())),
            Err(_) => refuse(UNREADABLE),
        }
    }

    /// Efface tout ce qui concerne ce compte.
    pub fn delete(&self, uid: u32) -> Res<()> {
        for ext in ["face", "fails", "secret", "login", "nolock"] {
            self.remove(uid, ext)?;
        }
        Ok(())
    }

    /// Échecs consécutifs. Un compteur illisible vaut le maximum.
    pub fn fails(&self, uid: u32) -> Res<u32> {
        let raw = existing(fs::read(self.path(uid, "fails")))?;
        Ok(raw.map_or(0, |raw| std::str::from_utf8(&raw).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(MAX_FAILS)))
    }

    /// Change le compteur d'échecs.
    pub fn set_fails(&self, uid: u32, fails: u32) -> Res<()> {
        Ok(self.write(uid, "fails", fails.to_string().as_bytes())?)
    }
}
