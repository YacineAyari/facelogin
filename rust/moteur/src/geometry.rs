//! Redressement du visage à partir de ses 5 repères : œil, œil, nez, coin de la bouche, coin de la bouche.
use crate::image::Affine;

/// Un point de l'image.
pub type Point = [f32; 2];

/// Rotation, échelle et déplacement qui amènent au mieux les repères sur ceux attendus par le modèle de reconnaissance.
pub fn align(from: &[Point; 5]) -> Option<Affine> {
    const TO: [Point; 5] =
        [[38.2946, 51.6963], [73.5318, 51.5014], [56.0252, 71.7366], [41.5493, 92.3655], [70.7299, 92.2041]];
    const CENTER: Point = [56.0262, 71.9008];
    let mean = |axis: fn(&Point) -> f32| from.iter().map(axis).sum::<f32>() / 5.0;
    let (mx, my) = (mean(|p| p[0]), mean(|p| p[1]));
    let (mut a, mut b, mut spread) = (0.0_f64, 0.0_f64, 0.0_f64);
    for ([x, y], [u, v]) in from.iter().zip(TO) {
        let (x, y) = (f64::from(x - mx), f64::from(y - my));
        let (u, v) = (f64::from(u - CENTER[0]), f64::from(v - CENTER[1]));
        a += u * x + v * y;
        b += v * x - u * y;
        spread += x * x + y * y;
    }
    let (a, b) = (a / spread, b / spread);
    let (mx, my) = (f64::from(mx), f64::from(my));
    let m = [a, -b, f64::from(CENTER[0]) - a * mx + b * my, b, a, f64::from(CENTER[1]) - b * mx - a * my];
    m.iter().all(|v| v.is_finite()).then_some(m)
}

/// Ajustement de `from` sur `to` qui ignore les points trop écartés (plus de 3 pixels). Mêmes tirages qu'OpenCV, pour
/// retenir les mêmes points.
pub fn robust(from: &[Point; 5], to: &[Point; 5]) -> Option<Affine> {
    let mut state = u64::MAX;
    let mut pick = || {
        state = (state & 0xffff_ffff).wrapping_mul(4_164_903_690).wrapping_add(state >> 32);
        ((state & 0xffff_ffff) % 5) as usize
    };
    let (mut best, mut good) = ([false; 5], 1);
    let (mut turn, mut turns) = (0, 2000);
    while turn < turns {
        turn += 1;
        let i = pick();
        let j = loop {
            let j = pick();
            if j != i {
                break j;
            }
        };
        let pair = [i, j].map(|k| from.iter().zip(to).nth(k));
        let [Some((p, u)), Some((q, v))] = pair else { return None };
        let model = fit([(p, u), (q, v)].into_iter()).map(|v| v as f32);
        let mut near = [false; 5];
        for (near, ([x, y], [u, v])) in near.iter_mut().zip(from.iter().zip(to)) {
            let dx = model[0] * x + model[1] * y + model[2] - u;
            let dy = model[3] * x + model[4] * y + model[5] - v;
            *near = dx * dx + dy * dy <= 9.0;
        }
        let count = near.iter().filter(|n| **n).count();
        if count > good {
            (best, good) = (near, count);
            // Nombre de tirages suffisant pour être sûr à 99 % d'avoir vu le bon.
            let miss = 1.0 - (count as f64 / 5.0).powi(2);
            let needed = if miss < f64::MIN_POSITIVE { 0.0 } else { (0.01_f64.ln() / miss.ln()).round() };
            turns = turns.min(needed as i32);
        }
    }
    if good < 2 {
        return None;
    }
    let m = fit(from.iter().zip(to).zip(best).filter(|(_, near)| *near).map(|(pair, _)| pair));
    m.iter().all(|v| v.is_finite()).then_some(m)
}

/// Rotation, échelle et déplacement au sens des moindres carrés.
fn fit<'a>(pairs: impl Iterator<Item = (&'a Point, &'a Point)> + Clone) -> Affine {
    let mut sums = [0.0_f64; 5];
    for (p, q) in pairs.clone() {
        let values = [1.0, f64::from(p[0]), f64::from(p[1]), f64::from(q[0]), f64::from(q[1])];
        sums.iter_mut().zip(values).for_each(|(s, v)| *s += v);
    }
    let [n, sx, sy, su, sv] = sums;
    let (mx, my, mu, mv) = (sx / n, sy / n, su / n, sv / n);
    let (mut a, mut b, mut spread) = (0.0, 0.0, 0.0);
    for (p, q) in pairs {
        let (x, y) = (f64::from(p[0]) - mx, f64::from(p[1]) - my);
        let (u, v) = (f64::from(q[0]) - mu, f64::from(q[1]) - mv);
        a += u * x + v * y;
        b += v * x - u * y;
        spread += x * x + y * y;
    }
    let (a, b) = (a / spread, b / spread);
    [a, -b, mu - a * mx + b * my, b, a, mv - b * mx - a * my]
}

/// Rotation de la tête : position du nez entre les yeux et la bouche. Stable si l'image est inclinée.
pub fn yaw(p: &[Point; 5]) -> f64 {
    let [a, b, nose, c, d] = p.map(|[x, y]| [f64::from(x), f64::from(y)]);
    let eye = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let x = [b[0] - a[0], b[1] - a[1]];
    let y = [(c[0] + d[0]) / 2.0 - eye[0], (c[1] + d[1]) / 2.0 - eye[1]];
    let n = [nose[0] - eye[0], nose[1] - eye[1]];
    (n[0] * y[1] - y[0] * n[1]) / (x[0] * y[1] - y[0] * x[1])
}
