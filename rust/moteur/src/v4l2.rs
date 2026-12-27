//! Accès direct à la caméra par le noyau (V4L2). Seul fichier du moteur qui contient du code `unsafe`.
//! Les structures du noyau sont lues et écrites à leur position, comme sur tout Linux 64 bits.
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::ptr::{self, NonNull};
use std::time::Duration;

const READ: u32 = 2;
const WRITE: u32 = 1;
const CAPTURE: u32 = 1;
const MMAP: u32 = 1;
const GREY: [u8; 4] = *b"GREY";
const BUFFERS: u32 = 4;
/// Taille de `struct v4l2_buffer`.
const BUFFER: usize = 88;

#[cfg(not(all(target_pointer_width = "64", target_endian = "little")))]
compile_error!("les structures du noyau ne sont décrites que pour les processeurs 64 bits petit-boutistes");

fn get(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes)
}

fn put(data: &mut [u8], at: usize, value: u32) {
    if let Some(to) = data.get_mut(at..at + 4) {
        to.copy_from_slice(&value.to_le_bytes());
    }
}

/// Demande au pilote. Le numéro annonce exactement la taille de `data` : le noyau ne lit et n'écrit rien au-delà.
fn ask(file: &File, direction: u32, number: u32, data: &mut [u8]) -> io::Result<()> {
    let request = direction << 30 | (data.len() as u32 & 0x3fff) << 16 | u32::from(b'V') << 8 | number;
    loop {
        // SAFETY: le descripteur est ouvert et `data` est accessible en écriture sur la taille annoncée au noyau.
        // Aucune des demandes utilisées ici ne contient d'adresse que le noyau suivrait.
        if unsafe { libc::ioctl(file.as_raw_fd(), libc::c_ulong::from(request), data.as_mut_ptr()) } >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path)
}

/// Ce que propose une caméra.
pub struct Details {
    pub name: String,
    pub formats: Vec<[u8; 4]>,
    /// Tailles possibles en gris 8 bits.
    pub sizes: Vec<[u32; 2]>,
}

/// Décrit une caméra ; `None` si ce n'en est pas une.
pub fn describe(path: &Path) -> io::Result<Option<Details>> {
    let file = open(path)?;
    let mut cap = [0; 104];
    ask(&file, READ, 0, &mut cap)?;
    if get(&cap, 88) & 1 == 0 {
        return Ok(None);
    }
    let mut formats = Vec::new();
    for i in 0..64 {
        let mut format = [0; 64];
        put(&mut format, 0, i);
        put(&mut format, 4, CAPTURE);
        if ask(&file, READ | WRITE, 2, &mut format).is_err() {
            break;
        }
        formats.push(get(&format, 44).to_le_bytes());
    }
    let mut sizes = Vec::new();
    for i in 0..if formats.contains(&GREY) { 64 } else { 0 } {
        let mut size = [0; 44];
        put(&mut size, 0, i);
        put(&mut size, 4, u32::from_le_bytes(GREY));
        if ask(&file, READ | WRITE, 74, &mut size).is_err() {
            break;
        }
        let v = |n: usize| get(&size, 12 + 4 * n);
        // Taille fixe, ou plage (largeur min, max, pas, hauteur min, max, pas).
        sizes.push(if get(&size, 8) == 1 { [v(0), v(1)] } else { [v(0).max(v(1).min(640)), v(3).max(v(4).min(480))] });
    }
    let name = cap.iter().skip(16).take(32).copied().take_while(|b| *b != 0).collect::<Vec<u8>>();
    Ok(Some(Details { name: String::from_utf8_lossy(&name).into_owned(), formats, sizes }))
}

/// Zone de mémoire partagée avec le pilote, où il écrit une image.
struct Shared {
    start: NonNull<u8>,
    len: usize,
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: `start` et `len` viennent de `mmap`, et cette zone n'est rendue qu'une fois.
        unsafe { libc::munmap(self.start.as_ptr().cast(), self.len) };
    }
}

/// Caméra en marche. Elle s'éteint quand la valeur est détruite.
pub struct Stream {
    buffers: Vec<Shared>,
    file: File,
    w: usize,
    h: usize,
    /// Octets par ligne.
    line: usize,
}

impl Stream {
    /// Allume la caméra en gris 8 bits. Échoue si elle n'accepte pas exactement cette taille.
    pub fn start(path: &Path, w: u32, h: u32) -> io::Result<Self> {
        let file = open(path)?;
        let mut format = [0; 208];
        for (at, value) in [(0, CAPTURE), (8, w), (12, h), (16, u32::from_le_bytes(GREY)), (20, 1)] {
            put(&mut format, at, value);
        }
        ask(&file, READ | WRITE, 5, &mut format)?;
        if (get(&format, 8), get(&format, 12), get(&format, 16).to_le_bytes()) != (w, h, GREY) {
            return Err(io::Error::new(ErrorKind::Unsupported, "format refusé par la caméra"));
        }
        let (w, h) = (w as usize, h as usize);
        let line = (get(&format, 24) as usize).max(w);
        let mut wanted = [0; 20];
        for (at, value) in [(0, BUFFERS), (4, CAPTURE), (8, MMAP)] {
            put(&mut wanted, at, value);
        }
        ask(&file, READ | WRITE, 8, &mut wanted)?;
        let mut stream = Self { buffers: Vec::new(), file, w, h, line };
        for i in 0..get(&wanted, 0) {
            let mut buffer = stream.buffer(i);
            ask(&stream.file, READ | WRITE, 9, &mut buffer)?;
            let len = get(&buffer, 72) as usize;
            // SAFETY: le noyau choisit l'adresse ; décalage et longueur sont ceux que le pilote vient de donner.
            let start = unsafe {
                let access = libc::PROT_READ;
                let offset = libc::off_t::from(get(&buffer, 64));
                libc::mmap(ptr::null_mut(), len, access, libc::MAP_SHARED, stream.file.as_raw_fd(), offset)
            };
            if start == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            let start = NonNull::new(start.cast()).ok_or(ErrorKind::OutOfMemory)?;
            stream.buffers.push(Shared { start, len });
            ask(&stream.file, READ | WRITE, 15, &mut buffer)?;
        }
        ask(&stream.file, WRITE, 18, &mut CAPTURE.to_le_bytes())?;
        Ok(stream)
    }

    fn buffer(&self, index: u32) -> [u8; BUFFER] {
        let mut buffer = [0; BUFFER];
        for (at, value) in [(0, index), (4, CAPTURE), (60, MMAP)] {
            put(&mut buffer, at, value);
        }
        buffer
    }

    /// Image suivante. `None` si rien n'arrive dans le délai, ou si l'image est abîmée.
    pub fn next(&mut self, wait: Duration) -> io::Result<Option<Vec<u8>>> {
        let mut fd = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: `fd` est une variable locale et un seul élément est annoncé.
        let ready = unsafe { libc::poll(&mut fd, 1, libc::c_int::try_from(wait.as_millis()).unwrap_or(1000)) };
        if ready < 0 && io::Error::last_os_error().kind() != ErrorKind::Interrupted {
            return Err(io::Error::last_os_error());
        }
        if ready <= 0 {
            return Ok(None);
        }
        let mut buffer = self.buffer(0);
        match ask(&self.file, READ | WRITE, 17, &mut buffer) {
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
            other => other?,
        }
        let used = get(&buffer, 8) as usize;
        let need = self.line * (self.h - 1) + self.w;
        let broken = get(&buffer, 12) & 0x40 != 0; // V4L2_BUF_FLAG_ERROR
        let shared = self.buffers.get(get(&buffer, 0) as usize).ok_or(ErrorKind::InvalidData)?;
        let image = (!broken && used >= need && shared.len >= need).then(|| {
            // SAFETY: la zone fait au moins `need` octets, et le pilote n'y écrit pas tant qu'elle ne lui est pas
            // rendue, quelques lignes plus bas.
            let data = unsafe { std::slice::from_raw_parts(shared.start.as_ptr(), need) };
            data.chunks(self.line).flat_map(|line| line.iter().take(self.w)).copied().collect()
        });
        ask(&self.file, READ | WRITE, 15, &mut buffer)?;
        Ok(image)
    }

    /// Indicateur matériel du clapet. Le pilote ne le rafraîchit que caméra allumée.
    pub fn shutter_closed(&self) -> bool {
        let mut control = [0; 8];
        put(&mut control, 0, 0x009a_0910); // V4L2_CID_PRIVACY
        ask(&self.file, READ | WRITE, 27, &mut control).is_ok() && get(&control, 4) == 1
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = ask(&self.file, WRITE, 19, &mut CAPTURE.to_le_bytes());
    }
}
