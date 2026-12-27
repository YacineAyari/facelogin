//! Lecture et écriture des profils au format NPZ, celui des versions précédentes : aucun réenregistrement n'est
//! nécessaire, et une ancienne version peut relire les fichiers. Seul le contenu déjà authentifié par AES-GCM arrive ici.

/// Tableaux d'un fichier NPZ : nom, type (`descr`), dimensions et données.
pub struct Array {
    /// Nom, sans l'extension `.npy`.
    pub name: String,
    /// Type des éléments, comme `<f4`.
    pub kind: String,
    /// Dimensions, vides pour un nombre seul.
    pub shape: Vec<usize>,
    /// Octets bruts, petit-boutistes.
    pub data: Vec<u8>,
}

fn bytes(data: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    data.get(at..at.checked_add(len)?)
}

fn int(data: &[u8], at: usize, len: usize) -> Option<usize> {
    let value = bytes(data, at, len)?.iter().rev().fold(0u64, |n, b| n << 8 | u64::from(*b));
    usize::try_from(value).ok()
}

/// Valeur d'une clé de l'en-tête NPY, qui est un dictionnaire Python.
fn field<'a>(header: &'a str, key: &str) -> Option<&'a str> {
    let (_, rest) = header.split_once(&format!("'{key}':"))?;
    let rest = rest.trim_start();
    match rest.chars().next()? {
        '\'' => rest.get(1..)?.split('\'').next(),
        '(' => rest.get(1..)?.split(')').next(),
        _ => rest.split([',', '}']).next().map(str::trim),
    }
}

fn npy(name: &str, file: &[u8]) -> Option<Array> {
    if bytes(file, 0, 8)? != b"\x93NUMPY\x01\x00" {
        return None;
    }
    let start = 10 + int(file, 8, 2)?;
    let header = std::str::from_utf8(file.get(10..start)?).ok()?;
    if field(header, "fortran_order")? != "False" {
        return None;
    }
    let shape = field(header, "shape")?.split(',').map(str::trim).filter(|n| !n.is_empty());
    Some(Array {
        name: name.strip_suffix(".npy")?.into(),
        kind: field(header, "descr")?.into(),
        shape: shape.map(|n| n.parse().ok()).collect::<Option<_>>()?,
        data: file.get(start..)?.into(),
    })
}

/// Lit un NPZ non compressé. `None` si une partie est inattendue.
pub fn read(zip: &[u8]) -> Option<Vec<Array>> {
    let end = zip.len().checked_sub(22)?; // jamais de commentaire à la fin
    if bytes(zip, end, 4)? != b"PK\x05\x06" {
        return None;
    }
    let (count, mut at) = (int(zip, end + 10, 2)?, int(zip, end + 16, 4)?);
    let mut arrays = Vec::new();
    for _ in 0..count {
        if bytes(zip, at, 4)? != b"PK\x01\x02" || int(zip, at + 10, 2)? != 0 {
            return None;
        }
        let (size, local) = (int(zip, at + 24, 4)?, int(zip, at + 42, 4)?);
        let (name, extra, comment) = (int(zip, at + 28, 2)?, int(zip, at + 30, 2)?, int(zip, at + 32, 2)?);
        let data = local + 30 + int(zip, local + 26, 2)? + int(zip, local + 28, 2)?;
        arrays.push(npy(std::str::from_utf8(bytes(zip, at + 46, name)?).ok()?, bytes(zip, data, size)?)?);
        at += 46 + name + extra + comment;
    }
    Some(arrays)
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 })
    })
}

/// Écrit un NPZ non compressé. Les tailles sont de quelques dizaines de kilo-octets.
pub fn write(arrays: &[Array]) -> Option<Vec<u8>> {
    let (mut out, mut index) = (Vec::new(), Vec::new());
    for a in arrays {
        let shape = a.shape.iter().fold(String::new(), |text, n| text + &n.to_string() + ", ");
        let mut header = format!("{{'descr': '{}', 'fortran_order': False, 'shape': ({shape}), }}", a.kind);
        while (10 + header.len() + 1) % 64 != 0 {
            header.push(' ');
        }
        header.push('\n');
        let mut file = b"\x93NUMPY\x01\x00".to_vec();
        file.extend(u16::try_from(header.len()).ok()?.to_le_bytes());
        file.extend(header.as_bytes());
        file.extend(&a.data);

        let (name, size) = (format!("{}.npy", a.name), u32::try_from(file.len()).ok()?.to_le_bytes());
        // Version, options, méthode (0 : non compressé), heure, date (1er janvier 1980).
        let mut common = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
        common.extend(crc32(&file).to_le_bytes());
        common.extend(size);
        common.extend(size);
        common.extend(u16::try_from(name.len()).ok()?.to_le_bytes());
        common.extend([0, 0]);
        index.extend(b"PK\x01\x02\x14\x00");
        index.extend(&common);
        index.extend([0; 10]);
        index.extend(u32::try_from(out.len()).ok()?.to_le_bytes());
        index.extend(name.as_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(file);
    }
    let (count, start) = (u16::try_from(arrays.len()).ok()?.to_le_bytes(), u32::try_from(out.len()).ok()?);
    let size = u32::try_from(index.len()).ok()?;
    out.extend(index);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count);
    out.extend(count);
    out.extend(size.to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0, 0]);
    Some(out)
}
