//! Module PAM de Facelogin. Il lance l'assistant, un processus séparé, et n'interprète rien d'autre que son code
//! de sortie. Si le visage est reconnu : `PAM_SUCCESS`, et l'éventuelle sortie de l'assistant (mot de passe descellé,
//! à la connexion seulement) devient `PAM_AUTHTOK` pour ouvrir le trousseau. Toute erreur rend la main au mot de passe.

use std::ffi::{c_char, c_int, c_void, CStr, OsStr};
use std::io::{self, ErrorKind, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::{panic, ptr};

/// Chemin fixe : il ne dépend jamais de l'environnement. Seuls les essais le changent, à la compilation.
const HELPER: &str = match option_env!("FACELOGIN_ESSAI_ASSISTANT") {
    Some(path) => path,
    None => "/opt/facelogin/service/facelogin-pam",
};
/// Longueur maximale du mot de passe, sans l'octet nul final.
const MAX_SECRET: usize = 1024;

const PAM_SUCCESS: c_int = 0;
const PAM_AUTH_ERR: c_int = 7;
const PAM_IGNORE: c_int = 25;
const PAM_SERVICE: c_int = 1;
const PAM_RHOST: c_int = 4;
const PAM_AUTHTOK: c_int = 6;

/// `pam_handle_t`, opaque.
#[repr(C)]
pub struct PamHandle {
    _private: [u8; 0],
}

#[link(name = "pam")]
extern "C" {
    fn pam_get_user(pamh: *mut PamHandle, user: *mut *const c_char, prompt: *const c_char) -> c_int;
    fn pam_get_item(pamh: *const PamHandle, item: c_int, value: *mut *const c_void) -> c_int;
    fn pam_set_item(pamh: *mut PamHandle, item: c_int, value: *const c_void) -> c_int;
}

/// Accès sûr à la transaction PAM en cours.
struct Pam(*mut PamHandle);

impl Pam {
    /// # Safety
    /// `handle` doit être la transaction donnée par libpam, valide pendant toute la durée de vie de la valeur rendue.
    unsafe fn new(handle: *mut PamHandle) -> Option<Self> {
        (!handle.is_null()).then_some(Self(handle))
    }

    fn user(&self) -> Option<Vec<u8>> {
        let mut user = ptr::null();
        // SAFETY: la transaction est valide (voir `new`) et `user` est un emplacement local.
        if unsafe { pam_get_user(self.0, &mut user, ptr::null()) } != PAM_SUCCESS || user.is_null() {
            return None;
        }
        // SAFETY: libpam rend une chaîne terminée par un octet nul ; elle est copiée avant tout autre appel.
        let user = unsafe { CStr::from_ptr(user) }.to_bytes().to_vec();
        (!user.is_empty()).then_some(user)
    }

    /// Valeur d'un élément textuel, vide s'il est absent.
    fn text(&self, item: c_int) -> Vec<u8> {
        let mut value = ptr::null();
        // SAFETY: la transaction est valide et `value` est un emplacement local.
        if unsafe { pam_get_item(self.0, item, &mut value) } != PAM_SUCCESS || value.is_null() {
            return Vec::new();
        }
        // SAFETY: les éléments demandés ici (PAM_SERVICE, PAM_RHOST) sont des chaînes terminées par un octet nul.
        unsafe { CStr::from_ptr(value.cast()) }.to_bytes().to_vec()
    }

    fn set_password(&self, password: &CStr) -> bool {
        // SAFETY: la transaction est valide ; libpam copie la chaîne.
        unsafe { pam_set_item(self.0, PAM_AUTHTOK, password.as_ptr().cast()) == PAM_SUCCESS }
    }
}

/// Tampon de taille fixe, donc jamais recopié par une réallocation, et effacé à la fin.
struct Secret([u8; MAX_SECRET + 1]);

impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY: le pointeur et la longueur décrivent exactement le tableau.
        unsafe { libc::explicit_bzero(self.0.as_mut_ptr().cast(), self.0.len()) }
    }
}

impl Secret {
    /// Lit jusqu'à la fin du flux. `None` si le contenu dépasse la limite.
    fn read(&mut self, from: &mut impl Read) -> io::Result<Option<usize>> {
        let mut len = 0;
        while let Some(room) = self.0.get_mut(len..).filter(|r| !r.is_empty()) {
            match from.read(room) {
                Ok(0) => return Ok(Some(len)),
                Ok(n) => len += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }
}

/// Prépare le processus de l'assistant, entre `fork` et `exec`. N'utilise que des appels système directs.
fn before_exec(parent: libc::pid_t) -> io::Result<()> {
    // SAFETY: simples appels système, sans mémoire partagée ni allocation, autorisés après `fork`.
    let ready = unsafe {
        // GDM a abandonné : l'assistant ne doit pas lui survivre.
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0
            && libc::getppid() == parent
            // Aucun descripteur de GDM ne passe à l'assistant. Ils sont fermés par `exec`, et non tout de suite, car
            // la bibliothèque standard en garde un pour signaler un échec de lancement.
            && libc::syscall(libc::SYS_close_range, 3, libc::c_uint::MAX, libc::CLOSE_RANGE_CLOEXEC) == 0
    };
    if ready {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(libc::ECANCELED))
    }
}

fn authenticate(pam: &Pam, mode: &OsStr) -> Option<()> {
    let user = pam.user()?;
    let (service, rhost) = (pam.text(PAM_SERVICE), pam.text(PAM_RHOST));
    let parent = libc::pid_t::try_from(std::process::id()).ok()?;
    let mut command = Command::new(HELPER);
    command
        .arg(mode)
        .env_clear()
        .env("PAM_TYPE", "auth")
        .env("PATH", "/usr/bin:/bin")
        .env("PAM_USER", OsStr::from_bytes(&user))
        .env("PAM_SERVICE", OsStr::from_bytes(&service))
        .env("PAM_RHOST", OsStr::from_bytes(&rhost))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: `before_exec` ne fait que des appels système directs et n'alloue rien.
    unsafe { command.pre_exec(move || before_exec(parent)) };
    let mut child = command.spawn().ok()?;

    let mut secret = Secret([0; MAX_SECRET + 1]);
    let len = child.stdout.take().map(|mut out| secret.read(&mut out)); // `out` est fermé ici, avant l'attente
    if !child.wait().ok()?.success() {
        return None;
    }
    match len?.ok()?? {
        0 => Some(()),
        len => {
            let password = CStr::from_bytes_with_nul(secret.0.get(..=len)?).ok()?; // refuse un octet nul au milieu
            pam.set_password(password).then_some(())
        }
    }
}

/// Point d'entrée appelé par libpam pour `auth`.
///
/// # Safety
/// Appelée par libpam avec une transaction valide et `argc` chaînes dans `argv`.
#[no_mangle]
pub unsafe extern "C" fn pam_sm_authenticate(
    pamh: *mut PamHandle,
    _flags: c_int,
    argc: c_int,
    argv: *const *const c_char,
) -> c_int {
    let run = panic::catch_unwind(|| {
        // SAFETY: garanti par l'appelant.
        let pam = unsafe { Pam::new(pamh) }?;
        let mode = if argc > 0 && !argv.is_null() {
            // SAFETY: `argc` > 0, donc `argv[0]` est une chaîne valide.
            OsStr::from_bytes(unsafe { CStr::from_ptr(*argv) }.to_bytes())
        } else {
            OsStr::new("visage")
        };
        authenticate(&pam, mode)
    });
    if matches!(run, Ok(Some(()))) {
        PAM_SUCCESS
    } else {
        PAM_AUTH_ERR
    }
}

/// Facelogin n'établit aucun droit supplémentaire.
#[no_mangle]
pub extern "C" fn pam_sm_setcred(_: *mut PamHandle, _: c_int, _: c_int, _: *const *const c_char) -> c_int {
    PAM_IGNORE
}
