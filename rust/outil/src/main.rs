//! Outil d'essai de l'installateur et de la mise à jour. Il n'est jamais installé.
//!
//! - `pam SERVICE COMPTE visage|refus` : tente une authentification avec un mot de passe volontairement faux ;
//! - `demande JSON` : pose une question au service et affiche sa réponse ;
//! - `profil UID` : donne à un compte d'essai un visage inventé, qui ne ressemble à personne.

use std::error::Error;
use std::ffi::{c_char, c_int, c_void, CString};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::time::Duration;
use std::{env, mem, ptr};

use serde_json::json;

type Res<T> = Result<T, Box<dyn Error>>;

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}

type Talk = extern "C" fn(c_int, *const *const Message, *mut *mut Response, *mut c_void) -> c_int;

#[repr(C)]
struct Conversation {
    talk: Talk,
    data: *mut c_void,
}

#[link(name = "pam")]
extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conversation: *const Conversation,
        handle: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_acct_mgmt(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_setcred(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(handle: *mut c_void, status: c_int) -> c_int;
}

const REINITIALIZE_CRED: c_int = 0x8;
const BUF_ERR: c_int = 5;

/// Répond un faux mot de passe à chaque question, et note qu'une question a été posée.
extern "C" fn talk(
    count: c_int,
    messages: *const *const Message,
    out: *mut *mut Response,
    asked: *mut c_void,
) -> c_int {
    let Ok(count) = usize::try_from(count) else { return BUF_ERR };
    // SAFETY: `calloc` rend une zone nulle de `count` réponses, que libpam libérera, ou un pointeur nul, vérifié.
    let answers = unsafe { libc::calloc(count, mem::size_of::<Response>()) }.cast::<Response>();
    if answers.is_null() {
        return BUF_ERR;
    }
    for i in 0..count {
        // SAFETY: libpam fournit `count` messages valides ; `answers` a la même longueur ; `asked` vient de `pam`.
        unsafe {
            if matches!((**messages.add(i)).style, 1 | 2) {
                (*answers.add(i)).text = libc::strdup(b"facelogin-faux-mot-de-passe\0".as_ptr().cast());
                *asked.cast::<bool>() = true;
            }
        }
    }
    // SAFETY: `out` est l'emplacement donné par libpam pour les réponses.
    unsafe { *out = answers };
    0
}

fn pam(service: &str, user: &str, want: &str) -> Res<bool> {
    let (service, user) = (CString::new(service)?, CString::new(user)?);
    let (mut asked, mut handle) = (false, ptr::null_mut());
    let conversation = Conversation { talk, data: ptr::addr_of_mut!(asked).cast() };
    // SAFETY: les chaînes, la conversation et `asked` vivent jusqu'à `pam_end`.
    if unsafe { pam_start(service.as_ptr(), user.as_ptr(), &conversation, &mut handle) } != 0 {
        return Err("PAM refuse de démarrer".into());
    }
    // SAFETY: `handle` vient d'être créé par `pam_start` et n'est plus utilisé après `pam_end`.
    let (auth, account, cred) = unsafe {
        let auth = pam_authenticate(handle, 0);
        let after =
            if auth == 0 { (pam_acct_mgmt(handle, 0), pam_setcred(handle, REINITIALIZE_CRED)) } else { (-1, -1) };
        pam_end(handle, auth);
        (auth, after.0, after.1)
    };
    // SAFETY: `asked` est local et libpam n'y accède plus. La lecture volatile tient compte de l'écriture par pointeur.
    let asked = unsafe { ptr::read_volatile(&asked) };
    println!("  auth={auth} compte={account} setcred={cred} mot_de_passe_demande={asked}");
    Ok(match want {
        "visage" => (auth, account, cred) == (0, 0, 0) && !asked,
        "refus" => auth != 0 && asked,
        _ => return Err("attendu : visage ou refus".into()),
    })
}

fn request(text: &str) -> Res<bool> {
    let mut socket = UnixStream::connect("/run/facelogin/socket")?;
    socket.set_read_timeout(Some(Duration::from_secs(70)))?;
    socket.write_all(format!("{text}\n").as_bytes())?;
    let mut line = String::new();
    BufReader::new(socket).read_line(&mut line)?;
    println!("{}", line.trim());
    Ok(true)
}

/// 40 vecteurs de longueur 1, répartis au hasard mais toujours les mêmes.
fn profile(uid: u32) -> Res<bool> {
    let mut state = 7_u64;
    let mut random = || {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as f64 / f64::from(1_u32 << 31) - 0.5
    };
    let vectors: Vec<Vec<f64>> = (0..40)
        .map(|_| {
            let v: Vec<f64> = (0..128).map(|_| (0..6).map(|_| random()).sum()).collect();
            let length = v.iter().map(|x| x * x).sum::<f64>().sqrt();
            v.iter().map(|x| x / length).collect()
        })
        .collect();
    request(&json!({ "cmd": "import", "uid": uid, "v": vectors, "yaw": 0.0 }).to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["pam", service, user, want] => pam(service, user, want),
        ["demande", text] => request(text),
        ["profil", uid] => uid.parse().map_err(Into::into).and_then(profile),
        _ => Err("usage : facelogin-essai pam SERVICE COMPTE visage|refus | demande JSON | profil UID".into()),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
