//! Ce que l'on mesure sur une image : le visage, son vecteur, les yeux et le relief. Aucune décision n'est prise ici.
use std::fs;
use std::io;
use std::path::Path;

use facelogin_modele::{Invalid, Model};
use serde_json::{json, Value};

use crate::geometry::{align, robust, yaw, Point};
use crate::image::Gray;

/// Part du visage pouvant sortir par le bas.
const CUT: f32 = 0.10;
/// Note minimale pour qu'une détection compte.
const SCORE: f32 = 0.6;
/// Recouvrement à partir duquel deux détections sont le même visage.
const OVERLAP: f64 = 0.3;

/// Mesures d'un visage exploitable.
#[derive(Debug, Clone)]
pub struct Face {
    /// Vecteur du visage, de longueur 1.
    pub v: Vec<f32>,
    /// Rotation de la tête.
    pub yaw: f64,
    /// Ouverture de chaque œil et inclinaison de la tête, si les points du visage sont fiables.
    pub gaze: Option<([f64; 2], f64)>,
    /// Contraste de la pupille, en part de la peau.
    pub pupil: f64,
    /// Luminosité des côtés du visage, en part de la peau.
    pub edge: f64,
    /// Part du visage trop blanche.
    pub sat: f64,
    /// Contraste du visage.
    pub contrast: f64,
}

/// Ce qui a été vu sur une image.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// Consigne de cadrage, vide si tout va bien.
    pub hint: &'static str,
    /// Position du visage : centre et largeur, en part de l'image.
    pub framing: Option<[f32; 3]>,
    /// Mesures, si le visage est exploitable.
    pub face: Option<Face>,
}

impl Seen {
    /// Message envoyé au service.
    pub fn message(&self) -> Value {
        let face = self.face.as_ref().map(|f| {
            json!({
                "v": f.v, "lacet": f.yaw, "yeux": f.gaze.map(|g| g.0), "haut": f.gaze.map(|g| g.1),
                "pupille": f.pupil, "cotes": f.edge, "sature": f.sat, "contraste": f.contrast,
            })
        });
        json!({ "consigne": self.hint, "cadre": self.framing, "visage": face })
    }
}

/// Une détection : cadre, repères et note.
struct Found {
    frame: [f32; 4],
    marks: [Point; 5],
    score: f32,
}

/// Les trois modèles, prêts à calculer.
pub struct Analyst {
    detector: Vec<u8>,
    threads: usize,
    /// Détecteur préparé pour la taille d'image reçue en dernier.
    ready: Option<([usize; 2], Model)>,
    recognizer: Model,
    points: Model,
}

fn wrong(e: Invalid) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.0)
}

/// Vrai si le modèle rend bien des résultats de ces tailles : ils sont lus ensuite sans autre vérification.
fn gives(model: &Model, sizes: &[usize]) -> bool {
    let outputs = model.outputs();
    outputs.len() == sizes.len() && outputs.iter().zip(sizes).all(|(o, n)| o.iter().product::<usize>() == *n)
}

impl Analyst {
    /// Charge les modèles du dossier.
    pub fn load(dir: &Path, threads: usize) -> io::Result<Self> {
        let model = |name: &str| Model::load(&fs::read(dir.join(name))?, threads).map_err(wrong);
        let (recognizer, points) = (model("reconnaissance.flm")?, model("points.flm")?);
        let fits = recognizer.input() == [112, 112, 3] && points.input() == [256, 256, 3];
        if !fits || !gives(&recognizer, &[128]) || !gives(&points, &[1434, 1, 1]) {
            return Err(wrong(Invalid("modèle inattendu")));
        }
        Ok(Self { detector: fs::read(dir.join("detection.flm"))?, threads, ready: None, recognizer, points })
    }

    /// Prépare le détecteur pour cette taille d'image, avant d'allumer la caméra.
    pub fn prepare(&mut self, w: usize, h: usize) -> io::Result<()> {
        let sides = [h.div_ceil(32) * 32, w.div_ceil(32) * 32];
        if self.ready.as_ref().map(|r| r.0) != Some(sides) {
            let model = Model::load_sized(&self.detector, self.threads, Some(sides)).map_err(wrong)?;
            let sizes: Vec<usize> = [1, 1, 4, 10]
                .iter()
                .flat_map(|n| [8, 16, 32].map(|stride| sides[0] / stride * (sides[1] / stride) * n))
                .collect();
            if model.input()[2] != 3 || !gives(&model, &sizes) {
                return Err(wrong(Invalid("modèle inattendu")));
            }
            self.ready = Some((sides, model));
        }
        Ok(())
    }

    /// Visages trouvés, du plus sûr au moins sûr.
    fn detect(&mut self, image: &Gray) -> io::Result<Vec<Found>> {
        self.prepare(image.width(), image.height())?;
        let Some(([_, wide], model)) = &mut self.ready else { return Ok(Vec::new()) };
        let wide = *wide;
        let mut input = vec![0.0; model.input().iter().product()];
        for (row, to) in image.pixels().chunks_exact(image.width()).zip(input.chunks_exact_mut(wide * 3)) {
            row.iter().zip(to.chunks_exact_mut(3)).for_each(|(v, to)| to.fill(f32::from(*v)));
        }
        let outputs = model.run(&input).map_err(wrong)?;
        let mut found = Vec::new();
        for (level, stride) in [8, 16, 32].into_iter().enumerate() {
            let output = |kind: usize| outputs.get(kind * 3 + level).map(Vec::as_slice).unwrap_or_default();
            let notes = output(0).iter().zip(output(1));
            let boxes = output(2).chunks_exact(4).zip(output(3).chunks_exact(10));
            let size = stride as f32;
            for (i, ((class, object), (place, marks))) in notes.zip(boxes).enumerate() {
                let score = (class.clamp(0.0, 1.0) * object.clamp(0.0, 1.0)).sqrt();
                if score < SCORE {
                    continue;
                }
                let (column, row) = ((i % (wide / stride)) as f32, (i / (wide / stride)) as f32);
                let &[x, y, w, h] = place else { continue };
                let (w, h) = (w.exp() * size, h.exp() * size);
                let frame = [(column + x) * size - w / 2.0, (row + y) * size - h / 2.0, w, h];
                let mut points = [[0.0; 2]; 5];
                for (to, from) in points.iter_mut().zip(marks.chunks_exact(2)) {
                    if let &[x, y] = from {
                        *to = [(x + column) * size, (y + row) * size];
                    }
                }
                found.push(Found { frame, marks: points, score });
            }
        }
        found.sort_by(|a, b| b.score.total_cmp(&a.score)); // l'ordre est conservé en cas d'égalité
        let mut kept: Vec<Found> = Vec::new();
        for new in found {
            if kept.iter().all(|old| overlap(&old.frame, &new.frame) <= OVERLAP) {
                kept.push(new);
            }
        }
        Ok(kept)
    }

    /// Analyse une image. Un menton légèrement coupé reste exploitable : la consigne accompagne alors les mesures.
    pub fn analyse(&mut self, gray: &Gray) -> io::Result<Seen> {
        let clear = gray.contrasted();
        let found = self.detect(&clear)?;
        let [face] = found.as_slice() else {
            let hint = if !found.is_empty() {
                "plusieurs visages visibles"
            } else if gray.mean() > 100.0 {
                "surexposé"
            } else {
                "aucun visage visible"
            };
            return Ok(Seen { hint, ..Seen::default() });
        };
        let [x, y, w, h] = face.frame;
        let (wide, tall) = (gray.width() as f32, gray.height() as f32);
        let framing = Some([(x + w / 2.0) / wide, (y + h / 2.0) / tall, w / wide]);
        let (low, high) = (y + h > tall - 4.0, y < 4.0);
        let aside = x < 4.0 || x + w > wide - 4.0;
        let hint = if low {
            "inclinez l'écran vers le bas ou remontez-vous"
        } else if high {
            "inclinez l'écran vers le haut ou baissez-vous"
        } else if aside {
            "recentrez-vous"
        } else if w < 70.0 {
            "approchez-vous"
        } else {
            ""
        };
        let cut = low && !high && !aside && w >= 70.0 && (y + h - tall) / h <= CUT;
        let crop = gray.part([x as i64, (x + w) as i64], [y as i64, (y + h) as i64]);
        if (!hint.is_empty() && !cut) || crop.is_empty() {
            return Ok(Seen { hint, framing, face: None });
        }
        let v = self.vector(&clear, &face.marks)?;
        let gaze = self.gaze(&clear, face)?;
        let (pupil, edge) = flatness(gray, &face.marks);
        let count = crop.len() as f64;
        let mean = crop.iter().map(|&p| f64::from(p)).sum::<f64>() / count;
        let contrast = (crop.iter().map(|&p| (f64::from(p) - mean).powi(2)).sum::<f64>() / count).sqrt();
        let sat = crop.iter().filter(|&&p| p > 250).count() as f64 / count;
        let yaw = yaw(&face.marks);
        let face = v.filter(|_| yaw.is_finite()).map(|v| Face { v, yaw, gaze, pupil, edge, sat, contrast });
        Ok(Seen { hint, framing, face })
    }

    /// Vecteur du visage redressé.
    fn vector(&mut self, image: &Gray, marks: &[Point; 5]) -> io::Result<Option<Vec<f32>>> {
        let Some(face) = align(marks).and_then(|m| image.warped(&m, 112, 112)) else { return Ok(None) };
        let input: Vec<f32> = face.pixels().iter().flat_map(|&p| [f32::from(p); 3]).collect();
        let v = self.recognizer.run(&input).map_err(wrong)?.pop().unwrap_or_default();
        let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        Ok((length.is_finite() && length > 0.0).then(|| v.iter().map(|x| x / length).collect()))
    }

    /// Ouverture des yeux et inclinaison de la tête.
    fn gaze(&mut self, image: &Gray, face: &Found) -> io::Result<Option<([f64; 2], f64)>> {
        // Coins de l'œil, puis trois paires (paupière haute, basse).
        const EYES: [([usize; 2], [[usize; 2]; 3]); 2] =
            [([33, 133], [[160, 144], [159, 145], [158, 153]]), ([362, 263], [[385, 380], [386, 374], [387, 373]])];
        let ([x, y, w, h], [a, b, ..]) = (face.frame, face.marks);
        let angle = f64::from((b[1] - a[1]).atan2(b[0] - a[0]));
        let scale = 256.0 / f64::from(1.5 * w.max(h));
        let (cx, cy) = (f64::from(x + w / 2.0), f64::from(y + h / 2.0));
        let (cos, sin) = (angle.cos() * scale, angle.sin() * scale);
        let m = [cos, sin, 128.0 - cos * cx - sin * cy, -sin, cos, 128.0 + sin * cx - cos * cy];
        let Some(crop) = image.warped(&m, 256, 256) else { return Ok(None) };
        let input: Vec<f32> = crop.pixels().iter().flat_map(|&p| [f32::from(p) / 255.0; 3]).collect();
        let outputs = self.points.run(&input).map_err(wrong)?;
        let [points, score, _] = outputs.as_slice() else { return Ok(None) };
        if !score.first().is_some_and(|s| *s >= 0.5) {
            return Ok(None);
        }
        let point = |i: usize| match points.get(3 * i..3 * i + 3) {
            Some(&[x, y, z]) => [x, y, z],
            _ => [f32::NAN; 3],
        };
        let between = |[i, j]: [usize; 2]| {
            let (a, b) = (point(i), point(j));
            f64::from((a[0] - b[0]).hypot(a[1] - b[1]))
        };
        // Du menton au front : 8 de face, 43 menton très levé, -20 baissé.
        let (top, chin) = (point(10), point(152));
        let up = f64::from(top[2] - chin[2]).atan2(between([10, 152])).to_degrees();
        let mut open = [0.0; 2];
        for (open, (corners, lids)) in open.iter_mut().zip(EYES) {
            let width = between(corners);
            if width < 1.0 {
                return Ok(None);
            }
            *open = lids.map(between).iter().sum::<f64>() / 3.0 / width;
        }
        Ok((up.is_finite() && open.iter().all(|o| o.is_finite())).then_some((open, up)))
    }
}

/// Part commune de deux cadres, arrondis au pixel.
fn overlap(a: &[f32; 4], b: &[f32; 4]) -> f64 {
    let ([ax, ay, aw, ah], [bx, by, bw, bh]) = (a.map(|v| i64::from(v as i32)), b.map(|v| i64::from(v as i32)));
    let common = ((ax + aw).min(bx + bw) - ax.max(bx)).max(0) * ((ay + ah).min(by + bh) - ay.max(by)).max(0);
    let all = aw * ah + bw * bh - common;
    if all <= 0 {
        return 1.0;
    }
    common as f64 / all as f64
}

/// Milieu des valeurs triées.
fn median(sorted: &[u8]) -> f64 {
    let half = sorted.len() / 2;
    let at = |i: usize| f64::from(sorted.get(i).copied().unwrap_or(0));
    if sorted.len() % 2 == 1 {
        at(half)
    } else {
        (at(half) + at(half.wrapping_sub(1))) / 2.0
    }
}

/// Indices de relief sans aucun geste : contraste de la pupille et luminosité des côtés du visage, en part de la peau.
/// Une feuille imprimée a des pupilles pâles et des côtés aussi éclairés que les joues. En cas de doute : refusé.
fn flatness(gray: &Gray, marks: &[Point; 5]) -> (f64, f64) {
    const DOUBT: (f64, f64) = (0.0, 9.0);
    const PLACE: [Point; 5] = [[44.0, 52.0], [84.0, 52.0], [64.0, 76.0], [48.0, 98.0], [80.0, 98.0]];
    let Some(face) = robust(marks, &PLACE).and_then(|m| gray.warped(&m, 128, 128)) else { return DOUBT };
    let mean = |x: [i64; 2], y: [i64; 2]| {
        let part = face.part(x, y);
        part.iter().map(|&p| f64::from(p)).sum::<f64>() / part.len().max(1) as f64
    };
    let skin = (mean([48, 80], [22, 38]) + mean([30, 46], [68, 84]) + mean([82, 98], [68, 84])) / 3.0 + 1.0;
    let sides = (mean([18, 26], [68, 84]) + mean([102, 110], [68, 84])) / 2.0;
    let [a, b, ..] = marks.map(|[x, y]| [f64::from(x), f64::from(y)]);
    let r = (((b[0] - a[0]).hypot(b[1] - a[1]) * 0.18) as i64).max(4);
    let mut pupil = f64::INFINITY;
    for [x, y] in [a, b].map(|p| p.map(|v| v as i64)) {
        let mut eye = gray.part([x.saturating_sub(r), x.saturating_add(r)], [y.saturating_sub(r), y.saturating_add(r)]);
        if eye.len() < 16 {
            return DOUBT;
        }
        eye.sort_unstable();
        pupil = pupil.min(median(&eye) - f64::from(eye.first().copied().unwrap_or(0)));
    }
    (pupil / skin, sides / skin)
}
