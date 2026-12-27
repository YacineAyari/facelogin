//! Toutes les décisions : ressemblance, regard, détection de photo, enregistrement. Les seuils sont ceux de
//! `src/facelogin.py`, qui sert encore aux mesures ; les essais vérifient qu'ils restent identiques.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::engine::{End, Engine, Frame, Frames, Observation};
use crate::store::{Face, Profile, DIM};
use crate::{refuse, Res};

/// Similarité minimale avec le visage enregistré.
pub const T_MATCH: f64 = 0.65;
/// Images concordantes exigées, à la suite.
pub const N_MATCH: usize = 3;
/// Écart de rotation accepté pour « regarde l'écran ».
pub const T_FRONT: f64 = 0.25;
/// Ouverture minimale de chaque œil.
pub const T_OPEN: f64 = 0.11;
/// Contraste minimal de la pupille.
pub const T_PUPIL: f64 = 0.35;
/// Luminosité maximale des côtés du visage par rapport aux joues.
pub const T_EDGE: f64 = 0.65;
/// Rapport côtés / pupille maximal.
pub const T_FLAT: f64 = 1.6;

/// Images d'un visage inconnu, ou d'une photo, avant d'abandonner : environ 3 s.
const UNKNOWN_FRAMES: usize = 22;
/// Images sans relief à partir desquelles l'essai compte comme un échec.
pub const FLAT_FRAMES: usize = 6;
/// Motif de refus d'une photo.
pub const FLAT: &str = "visage réel non confirmé : dégagez vos yeux, évitez les reflets";
/// Au-delà, les ajouts les plus anciens sont remplacés.
const MAX_VECTORS: usize = 120;
/// Inclinaison habituelle de face, en degrés.
const FRONT_UP: f64 = 8.0;
/// Images à capter pour chaque pose.
const NEED: usize = 8;
/// Temps laissé pour lire la consigne et bouger. Seuls les essais le changent, à la compilation.
const SETTLE: Duration =
    Duration::from_millis(if option_env!("FACELOGIN_ESSAI_SANS_ATTENTE").is_some() { 0 } else { 1500 });
const POSE: Duration = Duration::from_secs(20);
const POSES: [(&str, &str); 5] = [
    ("face", "Regardez l'écran, tête droite"),
    ("gauche", "Tournez légèrement la tête vers VOTRE GAUCHE"),
    ("droite", "Tournez légèrement la tête vers VOTRE DROITE"),
    ("haut", "Levez légèrement le menton"),
    ("bas", "Baissez légèrement le menton"),
];
const MORE: [(&str, &str); 2] =
    [("face", "Regardez l'écran normalement"), ("bouge", "Bougez doucement la tête en regardant l'écran")];

/// Médiane, 0 si la liste est vide.
pub fn median(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut v: Vec<f64> = values.into_iter().collect();
    v.sort_by(f64::total_cmp);
    let at = |i: usize| v.get(i).copied().unwrap_or_default();
    match v.len() {
        0 => 0.0,
        n if n % 2 == 1 => at(n / 2),
        n => (at(n / 2 - 1) + at(n / 2)) / 2.0,
    }
}

fn round(value: f64, digits: i32) -> f64 {
    let unit = 10f64.powi(digits);
    (value * unit).round() / unit
}

fn dot(a: &Face, b: &[f64; DIM]) -> f64 {
    a.iter().zip(b).map(|(x, y)| f64::from(*x) * y).sum()
}

fn mean<'a>(faces: impl ExactSizeIterator<Item = &'a Face>) -> [f64; DIM] {
    let count = faces.len().max(1) as f64;
    let mut sum = [0.0; DIM];
    for face in faces {
        sum.iter_mut().zip(face).for_each(|(s, x)| *s += f64::from(*x) / count);
    }
    sum
}

/// Ressemblance : moyenne des trois meilleurs vecteurs du profil.
pub fn similarity(profile: &Profile, face: &Face) -> f64 {
    let face = face.map(f64::from);
    let mut scores: Vec<f64> = profile.v.iter().map(|v| dot(v, &face)).collect();
    scores.sort_by(|a, b| b.total_cmp(a));
    scores.truncate(3);
    scores.iter().sum::<f64>() / scores.len().max(1) as f64
}

/// Tête face à l'écran et les deux yeux ouverts vers lui.
fn attentive(profile: &Profile, o: &Observation) -> bool {
    o.gaze.is_some_and(|(eyes, _)| eyes.iter().all(|e| *e >= T_OPEN)) && (o.yaw - profile.yaw).abs() < T_FRONT
}

/// Vrai si ces images montrent un visage en relief, et non une photo plate.
pub fn lifelike(obs: &[Observation]) -> bool {
    let (pupil, edge) = (median(obs.iter().map(|o| o.pupil)), median(obs.iter().map(|o| o.edge)));
    !obs.is_empty() && pupil >= T_PUPIL && edge <= T_EDGE.min(T_FLAT * pupil)
}

/// Bilan d'une recherche.
#[derive(Default)]
pub struct Search {
    /// Reconnu, attentif, et en relief.
    pub ok: bool,
    /// Images avec un visage exploitable.
    pub seen: usize,
    /// Images ressemblant au profil.
    pub known: usize,
    /// Images d'un autre visage, de face.
    pub unknown: usize,
    /// Images ressemblantes mais sans relief.
    pub flat: usize,
    /// Dernières ressemblances.
    pub scores: Vec<f64>,
    /// Derniers indices de relief : pupille, côtés.
    pub relief: Vec<(f64, f64)>,
    /// Interrompue.
    pub stopped: bool,
    /// Caméra masquée.
    pub blocked: bool,
    /// Dernière consigne de cadrage montrée.
    pub framing: String,
}

fn framing(hint: &str) -> &'static str {
    match hint {
        "inclinez l'écran vers le bas ou remontez-vous" => "cadre_bas",
        "inclinez l'écran vers le haut ou baissez-vous" => "cadre_haut",
        "recentrez-vous" => "cadre_centre",
        "approchez-vous" => "cadre_pres",
        _ => "recherche",
    }
}

fn keep_last<T>(list: &mut Vec<T>, value: T, max: usize) {
    if list.len() >= max {
        list.remove(0);
    }
    list.push(value);
}

/// Cherche un visage. S'arrête dès que la personne est reconnue et regarde l'écran, qu'un inconnu ou une photo
/// reste face à la caméra, ou que `stop` le demande. `live` reçoit l'état à afficher.
pub fn recognise(
    engine: &dyn Engine,
    profile: &Profile,
    wait: u64,
    stop: &dyn Fn() -> bool,
    live: &mut dyn FnMut(&'static str),
) -> Res<Search> {
    let mut r = Search::default();
    let mut good: Vec<Observation> = Vec::new(); // images concordantes à la suite, les N_MATCH dernières
    let (mut away, mut same) = (0, 0);
    let (mut shown, mut last) = ("", "");
    let mut frames = engine.open(wait, stop)?;
    let limit = Instant::now() + Duration::from_secs(wait + 5);
    while !stop() && Instant::now() < limit {
        let frame = match frames.next(stop)? {
            Ok(frame) => frame,
            Err(end) => {
                r.blocked = end == End::Blocked;
                break;
            }
        };
        let Some(o) = frame.face else {
            if frame.hint != "surexposé" {
                // La caméra sature sur ses premières images.
                good.clear();
                away = 0;
                let state = framing(&frame.hint);
                same = if state == last { same + 1 } else { 1 };
                last = state;
                if same == 6 {
                    // 0,8 s : évite de faire clignoter la consigne.
                    shown = state;
                    live(state);
                    if state != "recherche" {
                        r.framing = frame.hint;
                    }
                }
            }
            continue;
        };
        (same, last) = (0, "");
        if !matches!(shown, "" | "recherche") {
            shown = "";
            live("recherche");
        }
        r.seen += 1;
        let score = similarity(profile, &o.v);
        keep_last(&mut r.scores, score, 200);
        if score < T_MATCH {
            good.clear();
            r.unknown += usize::from((o.yaw - profile.yaw).abs() < T_FRONT);
            if r.unknown >= UNKNOWN_FRAMES && r.known < N_MATCH {
                break;
            }
            continue;
        }
        r.known += 1;
        if !attentive(profile, &o) {
            good.clear();
            away += 1;
            if away == 4 {
                live("regard");
            }
            continue;
        }
        away = 0;
        live("recherche");
        keep_last(&mut r.relief, (o.pupil, o.edge), 200);
        keep_last(&mut good, o, N_MATCH);
        if good.len() < N_MATCH {
            continue;
        }
        if lifelike(&good) {
            r.ok = true;
            break;
        }
        r.flat += 1;
        if r.flat >= UNKNOWN_FRAMES {
            break;
        }
    }
    r.stopped = !r.ok && stop();
    r.blocked = !r.ok && r.blocked;
    Ok(r)
}

/// Consigne pour atteindre la pose, ou "". `dy` : rotation, positive vers la gauche de la personne ; `du` : degrés vers
/// le haut. Au-delà de ces plages, le visage ne ressemble plus assez à la vue de face.
fn pose_hint(name: &str, dy: f64, du: f64, sim: f64) -> &'static str {
    let (v, low, high) = match name {
        "gauche" => (dy, 0.10, 0.45),
        "droite" => (-dy, 0.10, 0.45),
        "haut" => (du, 8.0, 25.0),
        "bas" => (-du, 8.0, 35.0),
        _ => return "",
    };
    if v < -low {
        "dans l'autre sens"
    } else if v < low {
        "encore un peu"
    } else if v > high || sim < 0.5 {
        "un peu moins, revenez vers l'écran"
    } else {
        ""
    }
}

/// Une capture guidée : caméra, consignes envoyées à l'interface, et demande d'arrêt.
struct Guide<'a> {
    frames: Box<dyn Frames>,
    say: &'a mut dyn FnMut(Value),
    stop: &'a dyn Fn() -> bool,
}

impl Guide<'_> {
    /// Capte les images d'une pose acceptées par `accept`, qui rend une consigne ou "". Envoie la position du visage
    /// en direct, jamais d'image. `front` : rotation et inclinaison de référence.
    fn capture(
        &mut self,
        (name, text): (&str, &str),
        (n, total): (usize, usize),
        front: (f64, f64),
        accept: &dyn Fn(&Observation) -> &'static str,
    ) -> Res<Vec<Observation>> {
        (self.say)(json!({ "info": text }));
        let (mut got, mut last) = (Vec::new(), String::new());
        let start = Instant::now();
        let mut blocked = false;
        while !(self.stop)() && start.elapsed() < POSE + SETTLE {
            let Frame { mut hint, framing, face } = match self.frames.next(self.stop)? {
                Ok(frame) => frame,
                Err(end) => {
                    blocked = end == End::Blocked;
                    break;
                }
            };
            let ready = start.elapsed() >= SETTLE;
            let turn = face.as_ref().map(|o| round(o.yaw - front.0, 3));
            let nod = face.as_ref().and_then(|o| o.gaze).map(|(_, up)| round(up - front.1, 1));
            if let Some(o) = face.filter(|_| hint.is_empty()) {
                hint = match () {
                    () if o.sat > 0.25 => "lumière trop forte",
                    () if o.contrast < 8.0 => "image trop sombre",
                    () => accept(&o),
                }
                .into();
                if ready && hint.is_empty() {
                    got.push(o);
                }
            }
            let shown = if ready { hint.as_str() } else { "" };
            (self.say)(json!({"live": {"pose": name, "n": n, "total": total, "got": got.len(), "need": NEED,
                                       "hint": shown, "box": framing, "turn": turn, "nod": nod}}));
            if ready && !hint.is_empty() && hint != last {
                (self.say)(json!({ "info": format!("  {hint}") }));
            }
            last = hint;
            if got.len() == NEED {
                if name == "face" && !lifelike(&got) {
                    return refuse(&format!("{FLAT}, rien n'a été modifié")); // jamais de photo dans le profil
                }
                (self.say)(json!({"info": "  capté"}));
                return Ok(got);
            }
        }
        refuse(match () {
            () if (self.stop)() => "interrompu, rien n'a été modifié",
            () if blocked => "caméra masquée ou clapet fermé, rien n'a été modifié",
            () => "pose non captée, rien n'a été modifié",
        })
    }
}

fn session(poses: usize) -> u64 {
    (POSE + SETTLE).as_secs() * poses as u64 + 10
}

/// Enregistre un nouveau visage, en cinq poses.
pub fn enroll(engine: &dyn Engine, say: &mut dyn FnMut(Value), stop: &dyn Fn() -> bool) -> Res<Profile> {
    let mut guide = Guide { frames: engine.open(session(POSES.len()), stop)?, say, stop };
    let mut v: Vec<Face> = Vec::new();
    let (mut front, mut typical) = (None, [0.0; DIM]);
    for (n, pose) in POSES.into_iter().enumerate() {
        let accept = |o: &Observation| match (o.gaze, front) {
            (None, _) => "revenez un peu vers l'écran",
            (_, None) => "",
            (Some((_, up)), Some((yaw0, up0))) => pose_hint(pose.0, o.yaw - yaw0, up - up0, dot(&o.v, &typical)),
        };
        let got = guide.capture(pose, (n, POSES.len()), front.unwrap_or((0.0, FRONT_UP)), &accept)?;
        if front.is_none() {
            let ups = got.iter().filter_map(|o| o.gaze).map(|(_, up)| up);
            front = Some((median(got.iter().map(|o| o.yaw)), median(ups)));
            typical = mean(got.iter().map(|o| &o.v));
        }
        v.extend(got.iter().map(|o| o.v));
    }
    if v.iter().any(|v| dot(v, &typical) < 0.3) {
        return refuse("captures incohérentes, rien n'a été modifié");
    }
    Ok(Profile { base: v.len(), v, yaw: front.map_or(0.0, |f| f.0), name: None })
}

/// Ajoute des captures à un profil existant. Refuse si ce n'est pas nettement la même personne.
pub fn improve(
    engine: &dyn Engine,
    profile: &Profile,
    say: &mut dyn FnMut(Value),
    stop: &dyn Fn() -> bool,
) -> Res<Profile> {
    let accept = |o: &Observation| {
        if (o.yaw - profile.yaw).abs() >= T_FRONT + 0.1 {
            "regardez l'écran"
        } else if similarity(profile, &o.v) < 0.42 {
            "visage différent de celui enregistré"
        } else {
            ""
        }
    };
    let mut guide = Guide { frames: engine.open(session(MORE.len()), stop)?, say, stop };
    let mut new: Vec<Face> = Vec::new();
    for (n, pose) in MORE.into_iter().enumerate() {
        let got = guide.capture(pose, (n, MORE.len()), (profile.yaw, FRONT_UP), &accept)?;
        new.extend(got.iter().map(|o| o.v));
    }
    if median(new.iter().map(|v| similarity(profile, v))) < 0.50 {
        return refuse("trop différent de l'enregistrement : refaites l'enregistrement complet");
    }
    let (base, added) = profile.v.split_at(profile.base.min(profile.v.len()));
    let room = MAX_VECTORS.saturating_sub(base.len()).max(new.len());
    let kept = added.iter().chain(&new).skip((added.len() + new.len()).saturating_sub(room));
    Ok(Profile { v: base.iter().chain(kept).copied().collect(), yaw: profile.yaw, base: base.len(), name: None })
}
