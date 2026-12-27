//! Choix de la caméra infrarouge et lecture de ses images utiles.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::image::Gray;
use crate::light::Light;
use crate::v4l2::{describe, Stream};

/// Attente maximale d'une image avant de considérer la caméra en panne.
const SILENCE: Duration = Duration::from_secs(5);

/// Une caméra infrarouge et la taille d'image choisie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// Chemin, stable d'un démarrage à l'autre si possible.
    pub device: PathBuf,
    /// Largeur et hauteur.
    pub size: [u32; 2],
    /// Nom donné par le fabricant.
    pub name: String,
}

impl Choice {
    /// Contenu de `camera.json`.
    pub fn json(&self) -> Value {
        let [w, h] = self.size;
        json!({ "device": self.device.to_string_lossy(), "name": self.name, "width": w, "height": h })
    }
}

/// Plus petite taille suffisante : la reconnaissance n'a pas besoin de plus.
fn pick(sizes: &[[u32; 2]]) -> Option<[u32; 2]> {
    let area = |s: &&[u32; 2]| s.iter().map(|n| u64::from(*n)).product::<u64>();
    sizes
        .iter()
        .filter(|s| matches!(s, [w, h] if *w >= 320 && *h >= 240))
        .min_by_key(area)
        .or(sizes.iter().max_by_key(area))
        .copied()
}

fn list(dir: &str, prefix: &str) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut paths: Vec<PathBuf> =
        entries.filter(|e| e.file_name().to_string_lossy().starts_with(prefix)).map(|e| e.path()).collect();
    paths.sort();
    paths
}

/// Nom qui ne change pas au redémarrage, contrairement à `/dev/videoN`.
fn stable(path: &Path) -> PathBuf {
    let same = |link: &PathBuf| fs::canonicalize(link).ok() == fs::canonicalize(path).ok();
    let links = list("/dev/v4l/by-path", "").into_iter().filter(same);
    links.min_by_key(|l| (l.to_string_lossy().contains("usbv"), l.clone())).unwrap_or_else(|| path.into())
}

/// Caméras infrarouges : seulement du gris 8 bits, contrairement à une webcam. La plus probable d'abord.
pub fn detect() -> Vec<Choice> {
    const COLOR: [&[u8; 4]; 8] = [b"MJPG", b"YUYV", b"UYVY", b"NV12", b"H264", b"RGB3", b"BGR3", b"YU12"];
    let mut found = Vec::new();
    for path in list("/dev", "video") {
        let Ok(Some(details)) = describe(&path) else { continue };
        if let Some(size) = pick(&details.sizes).filter(|_| !details.formats.iter().any(|f| COLOR.contains(&f))) {
            let name = details.name.to_lowercase();
            let named = [" ir", "infrared", "hello"].iter().any(|word| name.contains(word));
            found.push((!named, Choice { device: stable(&path), size, name: details.name }));
        }
    }
    found.sort_by_key(|(unnamed, _)| *unnamed);
    found.into_iter().map(|(_, choice)| choice).collect()
}

/// Caméra fixée par `camera.json` si elle est présente, sinon la première détectée.
pub fn select(root: &Path) -> Option<Choice> {
    let fixed = || {
        let c: Value = serde_json::from_slice(&fs::read(root.join("camera.json")).ok()?).ok()?;
        let side = |key: &str| u32::try_from(c.get(key)?.as_u64()?).ok().filter(|n| *n > 0);
        let name = c.get("name").and_then(Value::as_str).unwrap_or_default().into();
        let choice =
            Choice { device: c.get("device")?.as_str()?.into(), size: [side("width")?, side("height")?], name };
        choice.device.exists().then_some(choice)
    };
    fixed().or_else(|| detect().into_iter().next())
}

/// Suite d'images éclairées par l'émetteur infrarouge.
pub struct Camera {
    stream: Stream,
    size: [usize; 2],
    light: Light,
    end: Instant,
}

/// Pourquoi il n'y a plus d'image.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// Durée écoulée, ou arrêt demandé.
    Over,
    /// Clapet fermé ou objectif couvert.
    Blocked,
    /// Caméra en panne.
    Broken(&'static str),
}

impl Camera {
    /// Allume la caméra pour cette durée au plus.
    pub fn open(choice: &Choice, time: Duration) -> io::Result<Self> {
        let [w, h] = choice.size;
        let stream = Stream::start(&choice.device, w, h)?;
        Ok(Self { stream, size: [w as usize, h as usize], light: Light::default(), end: Instant::now() + time })
    }

    /// Prochaine image à analyser. Rend la main rapidement si `stop` le demande.
    pub fn next(&mut self, stop: &dyn Fn() -> bool) -> Result<Gray, End> {
        let [w, h] = self.size;
        let mut heard = Instant::now();
        loop {
            if stop() || Instant::now() >= self.end {
                return Err(End::Over);
            }
            let raw = self
                .stream
                .next(Duration::from_millis(100))
                .map_err(|_| End::Broken("caméra infrarouge débranchée"))?;
            let Some(raw) = raw else {
                if heard.elapsed() > SILENCE {
                    return Err(End::Broken("la caméra infrarouge ne renvoie plus d'images"));
                }
                continue;
            };
            heard = Instant::now();
            let image = Gray::new(w, h, raw).ok_or(End::Broken("format d'image inattendu"))?;
            self.light.shutter(self.stream.shutter_closed());
            let image = if self.light.blocked() { None } else { self.light.next(image) };
            if self.light.blocked() {
                return Err(End::Blocked);
            }
            if let Some(image) = image {
                return Ok(image);
            }
        }
    }
}
