//! Les deux visages animés : celui de l'écran de verrouillage, et celui qui guide l'enregistrement.
use std::cell::{Cell, RefCell};
use std::f64::consts::{PI, TAU};
use std::rc::Rc;
use std::time::Instant;

use gtk::cairo::{Context, LineCap};
use gtk::glib::ControlFlow;
use gtk::prelude::*;
use serde_json::Value;

type Color = [f64; 3];
const BLUE: Color = [0.21, 0.52, 0.89];
const AMBER: Color = [0.90, 0.58, 0.05];
const RED: Color = [0.88, 0.11, 0.14];

fn mix(a: Color, b: Color, part: f64) -> Color {
    let ([r, g, b0], [r2, g2, b2]) = (a, b);
    [r + (r2 - r) * part, g + (g2 - g) * part, b0 + (b2 - b0) * part]
}

fn paint(cr: &Context, [r, g, b]: Color, alpha: f64) {
    cr.set_source_rgba(r, g, b, alpha);
}

/// Une erreur de dessin laisse seulement un trait manquant.
fn stroke(cr: &Context) {
    let _ = cr.stroke();
}

fn area(size: i32) -> gtk::DrawingArea {
    gtk::DrawingArea::builder().content_width(size).content_height(size).halign(gtk::Align::Center).build()
}

/// Ce qu'exprime le visage simple.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mood {
    /// Au repos.
    Idle,
    /// Recherche en cours.
    Search,
    /// Reconnu.
    Happy,
    /// Les deux yeux ne regardent pas l'écran.
    Look,
    /// Refusé.
    Sad,
}

/// Le même visage animé que sur l'écran de verrouillage.
pub(crate) struct Face {
    pub(crate) area: gtk::DrawingArea,
    state: Rc<Cell<(Mood, Instant)>>,
}

impl Face {
    pub(crate) fn new(size: i32) -> Self {
        let (area, state) = (area(size), Rc::new(Cell::new((Mood::Idle, Instant::now()))));
        let shown = Rc::clone(&state);
        area.set_draw_func(move |_, cr, w, h| {
            let (mood, since) = shown.get();
            simple(cr, f64::from(w.min(h)), since.elapsed().as_secs_f64(), mood);
        });
        let shown = Rc::clone(&state);
        area.add_tick_callback(move |area, _| {
            let (mood, since) = shown.get();
            if mood == Mood::Search || since.elapsed().as_secs_f64() < 0.6 {
                area.queue_draw();
            }
            ControlFlow::Continue
        });
        Self { area, state }
    }

    pub(crate) fn set(&self, mood: Mood) {
        self.state.set((mood, Instant::now()));
        self.area.queue_draw();
    }

    pub(crate) fn mood(&self) -> Mood {
        self.state.get().0
    }
}

fn simple(cr: &Context, z: f64, t: f64, mood: Mood) {
    let color = match mood {
        Mood::Idle => [0.55, 0.58, 0.64],
        Mood::Search => BLUE,
        Mood::Happy => [0.15, 0.64, 0.41],
        Mood::Look => AMBER,
        Mood::Sad => RED,
    };
    let (c, r) = (z / 2.0, z * 0.42);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_width(z * 0.035);
    paint(cr, color, 0.25);
    cr.arc(c, c, r, 0.0, TAU);
    stroke(cr);
    paint(cr, color, 1.0);
    if mood == Mood::Search {
        cr.arc(c, c, r, t * 4.2, t * 4.2 + 1.6 + 0.6 * (t * 3.0).sin());
        stroke(cr);
    } else if mood != Mood::Idle {
        cr.arc(c, c, r, -PI / 2.0, -PI / 2.0 + TAU * (t / 0.35).min(1.0));
        stroke(cr);
    }
    let look = if mood == Mood::Search { (t * 2.4).sin() * z * 0.05 } else { 0.0 };
    for side in [-1.0, 1.0] {
        let (x, y, r) = (c + side * z * 0.13 + look, c - z * 0.07, z * 0.045);
        if mood == Mood::Happy {
            cr.arc(x, y + r, r * 1.3, PI, TAU);
        } else {
            let (a, b) = if mood == Mood::Look { (r, 0.0) } else { (0.0, r) };
            cr.move_to(x - a, y - b);
            cr.line_to(x + a, y + b);
        }
        stroke(cr);
    }
    let (y, m) = (c + z * 0.11, z * 0.12);
    if mood == Mood::Happy {
        cr.arc(c, y - z * 0.04, m, 0.15 * PI, 0.85 * PI);
    } else {
        cr.move_to(c - m * 0.6 + look, y + z * 0.02);
        cr.line_to(c + m * 0.6 + look, y + z * 0.02);
    }
    stroke(cr);
}

/// Les poses de l'enregistrement, et le mouvement libre de l'amélioration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pose {
    Front,
    Left,
    Right,
    Up,
    Down,
    Move,
}

impl Pose {
    const ALL: [Self; 6] = [Self::Front, Self::Left, Self::Right, Self::Up, Self::Down, Self::Move];

    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "face" => Self::Front,
            "gauche" => Self::Left,
            "droite" => Self::Right,
            "haut" => Self::Up,
            "bas" => Self::Down,
            "bouge" => Self::Move,
            _ => return None,
        })
    }

    /// Secteur de l'anneau : milieu et largeur.
    fn sector(self) -> Option<(f64, f64)> {
        Some(match self {
            Self::Front => return None,
            Self::Left => (PI, PI / 2.0),
            Self::Right => (0.0, PI / 2.0),
            Self::Up => (-PI / 2.0, PI / 2.0),
            Self::Down => (PI / 2.0, PI / 2.0),
            Self::Move => (-PI / 2.0, TAU),
        })
    }

    /// Sens du mouvement à montrer.
    fn aim(self) -> Option<(f64, f64)> {
        Some(match self {
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
            Self::Up => (0.0, -1.0),
            Self::Down => (0.0, 1.0),
            Self::Front | Self::Move => return None,
        })
    }
}

/// Part remplie de chaque pose ; `None` si elle n'a pas commencé.
#[derive(Clone, Copy, Default)]
struct Parts([Option<f64>; 6]);

impl Parts {
    fn get(&self, pose: Pose) -> Option<f64> {
        self.0.get(pose as usize).copied().flatten()
    }

    fn set(&mut self, pose: Pose, value: f64) {
        if let Some(part) = self.0.get_mut(pose as usize) {
            *part = Some(value);
        }
    }
}

/// Attitude du visage dessiné.
#[derive(Clone, Copy, Default)]
struct Look {
    turn: f64,
    nod: f64,
    x: f64,
    y: f64,
    zoom: f64,
    smile: f64,
    green: f64,
    red: f64,
    amber: f64,
    seen: f64,
}

impl Look {
    const REST: Self = Self {
        turn: 0.0,
        nod: 0.0,
        x: 0.0,
        y: 0.0,
        zoom: 1.0,
        smile: 0.0,
        green: 0.0,
        red: 0.0,
        amber: 0.0,
        seen: 0.0,
    };

    fn toward(&mut self, goal: &Self, part: f64) {
        let pairs = [
            (&mut self.turn, goal.turn),
            (&mut self.nod, goal.nod),
            (&mut self.x, goal.x),
            (&mut self.y, goal.y),
            (&mut self.zoom, goal.zoom),
            (&mut self.smile, goal.smile),
            (&mut self.green, goal.green),
            (&mut self.red, goal.red),
            (&mut self.amber, goal.amber),
            (&mut self.seen, goal.seen),
        ];
        pairs.into_iter().for_each(|(now, goal)| *now += (goal - *now) * part);
    }
}

struct Motion {
    pose: Option<Pose>,
    end: Option<bool>,
    goal: Look,
    now: Look,
    fill: Parts,
    want: Parts,
    since: Instant,
    last: Instant,
}

impl Motion {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            pose: None,
            end: None,
            goal: Look::REST,
            now: Look::REST,
            fill: Parts::default(),
            want: Parts::default(),
            since: now,
            last: now,
        }
    }

    fn feed(&mut self, live: &Value) {
        let number = |key: &str| live.get(key).and_then(Value::as_f64);
        let Some(pose) = live.get("pose").and_then(Value::as_str).and_then(Pose::named) else { return };
        if self.pose != Some(pose) {
            if let Some(done) = self.pose {
                self.want.set(done, 1.0);
            }
            (self.pose, self.since) = (Some(pose), Instant::now());
        }
        self.want.set(pose, number("got").unwrap_or(0.0) / number("need").unwrap_or(1.0).max(1.0));
        let place: Vec<f64> =
            live.get("box").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_f64).collect();
        let hint = live.get("hint").and_then(Value::as_str).is_some_and(|h| !h.is_empty());
        let goal = &mut self.goal;
        (goal.seen, goal.amber) = (0.0, 0.0);
        if let &[x, y, w] = place.as_slice() {
            goal.seen = 1.0;
            goal.amber = f64::from(u8::from(hint));
            goal.x = (0.5 - x).clamp(-0.3, 0.3);
            goal.y = (y - 0.5).clamp(-0.3, 0.3);
            goal.zoom = 1.0 + ((w - 0.4) * 0.6).clamp(-0.15, 0.15);
        }
        if let Some(turn) = number("turn") {
            goal.turn = (turn / 0.3).clamp(-1.6, 1.6);
        }
        if let Some(nod) = number("nod") {
            goal.nod = (nod / 18.0).clamp(-1.6, 1.6);
        }
    }

    fn finish(&mut self, ok: bool) {
        self.end = Some(ok);
        let (green, red, smile) = if ok { (1.0, 0.0, 1.0) } else { (0.0, 1.0, -0.6) };
        self.goal = Look { smile, green, red, seen: 1.0, ..Look::REST };
        if ok {
            self.want.set(Pose::Front, 1.0);
            self.want.0.iter_mut().flatten().for_each(|part| *part = 1.0);
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let time = now.duration_since(self.last).as_secs_f64().min(0.1);
        self.last = now;
        let part = 1.0 - (-time * 9.0).exp();
        self.now.toward(&self.goal, part);
        for pose in Pose::ALL {
            if let Some(want) = self.want.get(pose) {
                let fill = self.fill.get(pose).unwrap_or(0.0);
                self.fill.set(pose, fill + (want - fill) * part);
            }
        }
    }

    /// Remplissage et activité d'un trait de l'anneau.
    fn mark(&self, i: u32, angle: f64) -> (f64, bool) {
        let (mut lit, mut active) = (0.0_f64, false);
        for pose in Pose::ALL {
            let Some((middle, width)) = pose.sector() else { continue };
            let fill = self.fill.get(pose);
            if fill.is_none() && self.pose != Some(pose) {
                continue;
            }
            let fill = fill.unwrap_or(0.0);
            let away = ((angle - middle + PI).rem_euclid(TAU) - PI).abs();
            if pose == Pose::Move {
                lit = lit.max((fill * f64::from(TICKS) - f64::from(i)).clamp(0.0, 1.0));
            } else if away <= width / 2.0 + 1e-6 {
                lit = lit.max(((fill * (width / 2.0 + 0.05) - away) * 12.0).clamp(0.0, 1.0));
            } else {
                continue;
            }
            active |= self.pose == Some(pose);
        }
        (lit, active)
    }

    fn draw(&self, cr: &Context, z: f64, base: Color, clock: f64) {
        let (t, u) = (self.since.elapsed().as_secs_f64(), &self.now);
        let green = [0.18, 0.70, 0.45];
        let ink = mix(mix(mix(base, AMBER, u.amber * 0.9), green, u.green), RED, u.red);
        let c = z / 2.0;
        cr.set_line_cap(LineCap::Round);
        // Anneau : chaque secteur correspond à une pose.
        let done = mix(BLUE, green, u.green);
        for i in 0..TICKS {
            let a = TAU * f64::from(i) / f64::from(TICKS) - PI / 2.0;
            let (lit, active) = self.mark(i, a);
            let pulse = if active && self.end.is_none() { 0.22 * (0.5 + 0.5 * (t * 4.0).sin()) } else { 0.0 };
            let alpha = 0.16 + pulse;
            let (r0, r1) = (z * 0.435, z * (0.468 + 0.017 * lit));
            cr.set_line_width(z * 0.011);
            paint(cr, mix(mix(base, done, lit), RED, u.red * 0.6), alpha + (1.0 - alpha) * lit);
            cr.move_to(c + a.cos() * r0, c + a.sin() * r0);
            cr.line_to(c + a.cos() * r1, c + a.sin() * r1);
            stroke(cr);
        }
        // Tête.
        let see = 0.35 + 0.65 * u.seen;
        let (x, y, r) = (c + u.x * z * 0.22, c + u.y * z * 0.22, z * 0.29 * u.zoom);
        cr.set_line_width(z * 0.016);
        paint(cr, ink, 0.06 * see);
        cr.arc(x, y, r, 0.0, TAU);
        let _ = cr.fill();
        paint(cr, ink, 0.28 * see);
        cr.arc(x, y, r, 0.0, TAU);
        stroke(cr);
        let front = self.fill.get(Pose::Front).unwrap_or(0.0);
        if front > 0.005 {
            paint(cr, mix(done, RED, u.red), 1.0);
            cr.arc(x, y, r, -PI / 2.0, -PI / 2.0 + TAU * front);
            stroke(cr);
        }
        let look = if self.end.is_some() { 0.0 } else { (t * 2.4).sin() * 0.3 * (1.0 - u.seen) };
        let head = Head { x, y, r, blink: clock % 4.3 < 0.12 };
        head.features(cr, [-u.turn * 0.5 + look, -u.nod * 0.4], u.smile, ink, see);
        // Démonstration : un visage fantôme montre le mouvement attendu.
        let aim =
            self.pose.filter(|&p| self.end.is_none() && self.want.get(p).unwrap_or(0.0) < 0.3).and_then(Pose::aim);
        if let Some((ax, ay)) = aim {
            let step = t % 2.2;
            let k = 0.5 - 0.5 * (step.min(1.6) / 1.6 * PI).cos();
            let fade = (step / 2.2 * PI).sin();
            head.features(cr, [ax * 0.5 * k, ay * 0.4 * k], 0.0, BLUE, 0.45 * fade);
            cr.set_line_width(z * 0.016);
            paint(cr, BLUE, 0.3 + 0.7 * fade);
            let (q, s) = (z * (0.355 + 0.03 * k), z * 0.022);
            let (x, y) = (c + ax * q, c + ay * q);
            let (px, py) = (-ay, ax);
            cr.move_to(x + px * s * 1.5 - ax * s, y + py * s * 1.5 - ay * s);
            cr.line_to(x, y);
            cr.line_to(x - px * s * 1.5 - ax * s, y - py * s * 1.5 - ay * s);
            stroke(cr);
        }
    }
}

const TICKS: u32 = 72;

struct Head {
    x: f64,
    y: f64,
    r: f64,
    blink: bool,
}

impl Head {
    fn features(&self, cr: &Context, [dx, dy]: [f64; 2], smile: f64, color: Color, alpha: f64) {
        let r = self.r;
        paint(cr, color, alpha);
        cr.set_line_width(r * 0.075);
        let near = (dx * 1.1).cos();
        let blink = if self.blink { 0.12 } else { 1.0 };
        let (ex, ey) = (self.x + dx * r, self.y + dy * r - r * 0.16);
        for side in [-1.0, 1.0] {
            let (x, eye) = (ex + side * r * 0.31 * near, r * 0.11);
            if smile > 0.5 {
                cr.arc(x, ey + eye, eye * 1.25, PI, TAU);
            } else {
                cr.move_to(x, ey - eye * blink);
                cr.line_to(x, ey + eye * blink);
            }
            stroke(cr);
        }
        let (m, y, bend) = (r * 0.27 * near, self.y + dy * r + r * 0.32, r * 0.24 * smile);
        cr.move_to(ex - m, y);
        cr.curve_to(ex - m * 0.5, y + bend, ex + m * 0.5, y + bend, ex + m, y);
        stroke(cr);
    }
}

/// Visage qui suit la tête en direct, comme un miroir. Chaque pose remplit son secteur de l'anneau.
pub(crate) struct GuidedFace {
    pub(crate) area: gtk::DrawingArea,
    motion: Rc<RefCell<Motion>>,
}

impl GuidedFace {
    pub(crate) fn new(size: i32) -> Self {
        let (area, motion) = (area(size), Rc::new(RefCell::new(Motion::new())));
        let (shown, start) = (Rc::clone(&motion), Instant::now());
        area.set_draw_func(move |area, cr, w, h| {
            let color = area.color();
            let base = [color.red(), color.green(), color.blue()].map(f64::from);
            shown.borrow().draw(cr, f64::from(w.min(h)), base, start.elapsed().as_secs_f64());
        });
        let moved = Rc::clone(&motion);
        area.add_tick_callback(move |area, _| {
            moved.borrow_mut().tick();
            if area.is_mapped() {
                area.queue_draw();
            }
            ControlFlow::Continue
        });
        Self { area, motion }
    }

    pub(crate) fn reset(&self) {
        *self.motion.borrow_mut() = Motion::new();
    }

    pub(crate) fn feed(&self, live: &Value) {
        self.motion.borrow_mut().feed(live);
    }

    pub(crate) fn finish(&self, ok: bool) {
        self.motion.borrow_mut().finish(ok);
    }

    /// Rotation affichée, et nombre de poses presque remplies : pour les essais.
    pub(crate) fn shown(&self) -> (f64, usize) {
        let motion = self.motion.borrow();
        (motion.now.turn, motion.fill.0.iter().flatten().filter(|part| **part > 0.95).count())
    }
}
