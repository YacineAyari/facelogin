//! Appels directs au système communs aux programmes de Facelogin. Hors module PAM, il n'y a d'autre code `unsafe` que
//! l'accès à la caméra (`moteur/src/v4l2.rs`) et le calcul rapide (`modele`).

use std::error::Error;
use std::ffi::{CStr, CString, OsStr};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::mem::{size_of, ManuallyDrop, MaybeUninit};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::ptr;
use std::time::{Duration, Instant};

/// Interdit les copies de la mémoire du processus : ni vidage après incident, ni lecture par un autre programme.
pub fn protect_memory() {
    let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: appels système sans mémoire partagée, sauf `none`, valide pendant l'appel.
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
        libc::setrlimit(libc::RLIMIT_CORE, &none);
    }
}

/// Appelle `getpwnam_r` ou `getpwuid_r` avec un tampon assez grand, puis lit le résultat.
fn account<T>(
    call: impl Fn(*mut libc::passwd, *mut libc::c_char, usize, *mut *mut libc::passwd) -> libc::c_int,
    read: impl Fn(&libc::passwd) -> T,
) -> io::Result<Option<T>> {
    let mut buffer: Vec<libc::c_char> = vec![0; 4096];
    loop {
        let mut entry = MaybeUninit::<libc::passwd>::uninit();
        let mut found = ptr::null_mut();
        match call(entry.as_mut_ptr(), buffer.as_mut_ptr(), buffer.len(), &mut found) {
            // SAFETY: `found` non nul : `entry` est rempli, et ses chaînes désignent `buffer`, encore vivant ici.
            0 => return Ok((!found.is_null()).then(|| read(unsafe { entry.assume_init_ref() }))),
            libc::EINTR => {}
            libc::ERANGE if buffer.len() < 1 << 20 => buffer.resize(buffer.len() * 2, 0),
            code => return Err(io::Error::from_raw_os_error(code)),
        }
    }
}

/// Numéro du compte, ou une erreur s'il n'existe pas.
pub fn uid_of(user: &OsStr) -> Result<u32, Box<dyn Error>> {
    let name = CString::new(user.as_bytes())?;
    // SAFETY: `name` est une chaîne valide ; les autres pointeurs et la longueur viennent de `account`.
    let uid = account(|e, b, n, f| unsafe { libc::getpwnam_r(name.as_ptr(), e, b, n, f) }, |entry| entry.pw_uid)?;
    uid.ok_or_else(|| "compte inconnu".into())
}

/// Compte qui a lancé ce programme.
pub fn own_uid() -> u32 {
    // SAFETY: simple appel système, qui n'échoue jamais.
    unsafe { libc::getuid() }
}

/// Nom du compte, vide s'il n'existe pas.
pub fn name_of(uid: u32) -> io::Result<String> {
    let name = account(
        // SAFETY: les pointeurs et la longueur viennent de `account`.
        |e, b, n, f| unsafe { libc::getpwuid_r(uid, e, b, n, f) },
        // SAFETY: `pw_name` est une chaîne valide, contenue dans le tampon de `account`.
        |entry| unsafe { CStr::from_ptr(entry.pw_name) }.to_string_lossy().into_owned(),
    )?;
    Ok(name.unwrap_or_default())
}

/// Compte du programme à l'autre bout de la socket, garanti par le noyau.
pub fn peer_uid(socket: &UnixStream) -> io::Result<u32> {
    let mut cred = libc::ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: le descripteur est ouvert, et `len` est la taille exacte de `cred`.
    let code = unsafe {
        let value = ptr::addr_of_mut!(cred).cast();
        libc::getsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, value, &mut len)
    };
    if code == 0 && len as usize == size_of::<libc::ucred>() {
        Ok(cred.uid)
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Vrai si l'autre bout de la socket est parti. Ne lit rien et n'attend pas.
pub fn hung_up(socket: &UnixStream) -> bool {
    let mut byte = 0u8;
    // SAFETY: le descripteur est ouvert, et un seul octet est demandé dans une variable locale.
    let n = unsafe {
        let flags = libc::MSG_PEEK | libc::MSG_DONTWAIT;
        libc::recv(socket.as_raw_fd(), ptr::addr_of_mut!(byte).cast(), 1, flags)
    };
    n == 0 || (n < 0 && !matches!(io::Error::last_os_error().kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted))
}

/// Octets aléatoires du noyau.
pub fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    let mut done = 0;
    while let Some(room) = bytes.get_mut(done..).filter(|r| !r.is_empty()) {
        // SAFETY: le pointeur et la longueur décrivent exactement `room`.
        let n = unsafe { libc::getrandom(room.as_mut_ptr().cast(), room.len(), 0) };
        match usize::try_from(n) {
            Ok(n) => done += n,
            Err(_) if io::Error::last_os_error().kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(io::Error::last_os_error()),
        }
    }
    Ok(bytes)
}

/// Fichiers créés ensuite : lisibles par leur seul propriétaire.
pub fn private_files() {
    // SAFETY: simple appel système.
    unsafe { libc::umask(0o077) };
}

/// Écrit directement sur la sortie standard, sans copie intermédiaire.
pub fn write_stdout(data: &[u8]) -> io::Result<()> {
    // SAFETY: le descripteur 1 reste ouvert pendant tout le programme ; `ManuallyDrop` évite de le fermer.
    let mut out = ManuallyDrop::new(unsafe { File::from_raw_fd(1) });
    out.write_all(data)
}

/// Sortie d'une commande, tuée si elle dépasse le délai. Comme pour l'assistant précédent, son code n'est pas vérifié.
pub fn output(program: &str, args: &[&str], limit: Duration) -> Result<String, Box<dyn Error>> {
    let end = Instant::now() + limit;
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let read = child.stdout.take().ok_or("sortie absente").map(|mut out| read_until(&mut out, end));
    if !matches!(read, Ok(Ok(_))) {
        let _ = child.kill();
    }
    child.wait()?;
    Ok(String::from_utf8(read??)?)
}

fn read_until(out: &mut (impl Read + AsRawFd), end: Instant) -> io::Result<Vec<u8>> {
    let (mut data, mut part) = (Vec::new(), [0; 4096]);
    loop {
        let left = end.saturating_duration_since(Instant::now()).as_millis();
        let mut fd = libc::pollfd { fd: out.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: `fd` est une variable locale et un seul élément est annoncé.
        match unsafe { libc::poll(&mut fd, 1, libc::c_int::try_from(left).unwrap_or(libc::c_int::MAX)) } {
            0 => return Err(ErrorKind::TimedOut.into()),
            n if n < 0 && io::Error::last_os_error().kind() == ErrorKind::Interrupted => continue,
            n if n < 0 => return Err(io::Error::last_os_error()),
            _ => {}
        }
        match out.read(&mut part) {
            Ok(0) => return Ok(data),
            Ok(n) => data.extend_from_slice(part.get(..n).unwrap_or_default()),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
        if data.len() > 1 << 20 {
            return Err(ErrorKind::InvalidData.into());
        }
    }
}
