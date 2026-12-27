//! Opérations sur les images, écrites pour donner les mêmes valeurs qu'OpenCV, avec lequel les seuils ont été mesurés.
#![allow(clippy::indexing_slicing)] // indices calculés à partir des dimensions, vérifiées dans `Gray::new`

/// Image en niveaux de gris.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gray {
    w: usize,
    h: usize,
    data: Vec<u8>,
}

/// Transformation affine : (x, y) → (m0 x + m1 y + m2, m3 x + m4 y + m5).
pub type Affine = [f64; 6];

/// Arrondi à l'entier le plus proche (le pair en cas d'égalité), entre 0 et 255.
fn to_u8(x: f32) -> u8 {
    const SHIFT: f32 = 12_582_912.0; // au-delà de 2^23, l'addition arrondit elle-même à l'entier
    ((x.clamp(0.0, 255.0) + SHIFT) - SHIFT) as u8
}

/// Position dans l'image d'un point qui en dépasse, par réflexion sur le bord : `gfedcb|abcdefgh|gfedcba`.
fn mirror(i: isize, n: usize) -> usize {
    let n = n as isize;
    if n == 1 {
        return 0;
    }
    let i = i.rem_euclid(2 * (n - 1));
    i.min(2 * (n - 1) - i) as usize
}

impl Gray {
    /// `None` si les dimensions ne correspondent pas aux données, ou sont hors de tout usage normal.
    pub fn new(w: usize, h: usize, data: Vec<u8>) -> Option<Self> {
        ((16..=4096).contains(&w) && (16..=4096).contains(&h) && data.len() == w * h).then_some(Self { w, h, data })
    }

    /// Largeur.
    pub fn width(&self) -> usize {
        self.w
    }

    /// Hauteur.
    pub fn height(&self) -> usize {
        self.h
    }

    /// Tous les points, ligne par ligne.
    pub fn pixels(&self) -> &[u8] {
        &self.data
    }

    /// Luminosité moyenne.
    pub fn mean(&self) -> f64 {
        self.data.iter().map(|&v| u64::from(v)).sum::<u64>() as f64 / self.data.len() as f64
    }

    /// Points du rectangle, limité à l'image ; vide s'il est entièrement dehors.
    pub fn part(&self, [x0, x1]: [i64; 2], [y0, y1]: [i64; 2]) -> Vec<u8> {
        let fit = |v: i64, max: usize| v.clamp(0, max as i64) as usize;
        let (x0, x1, y0, y1) = (fit(x0, self.w), fit(x1, self.w), fit(y0, self.h), fit(y1, self.h));
        if x0 >= x1 {
            return Vec::new();
        }
        (y0..y1).flat_map(|y| &self.data[y * self.w + x0..y * self.w + x1]).copied().collect()
    }

    /// Cette image moins une autre de même taille, sans descendre sous zéro.
    pub fn minus(&self, other: &Self) -> Self {
        let data = self.data.iter().zip(&other.data).map(|(a, b)| a.saturating_sub(*b)).collect();
        Self { w: self.w, h: self.h, data }
    }

    /// Contraste renforcé par zones (CLAHE, 8 × 8 zones, limite 2).
    pub fn contrasted(&self) -> Self {
        const N: usize = 8;
        let (w, h) = (self.w, self.h);
        let (wide, tall) = if w % N == 0 && h % N == 0 { (w, h) } else { (w + N - w % N, h + N - h % N) };
        let (tw, th) = (wide / N, tall / N);
        let area = tw * th;
        let limit = ((2.0 * area as f64 / 256.0) as u32).max(1);
        let scale = 255.0 / area as f32;
        let mut tables = vec![[0_u8; 256]; N * N];
        for (tile, table) in tables.iter_mut().enumerate() {
            let mut hist = [0_u32; 256];
            for y in tile / N * th..(tile / N + 1) * th {
                let row = &self.data[mirror(y as isize, h) * w..][..w];
                for x in tile % N * tw..(tile % N + 1) * tw {
                    hist[usize::from(row[if x < w { x } else { mirror(x as isize, w) }])] += 1;
                }
            }
            // Ce qui dépasse la limite est réparti entre toutes les valeurs.
            let extra: u32 = hist.iter().map(|n| n.saturating_sub(limit)).sum();
            hist.iter_mut().for_each(|n| *n = (*n).min(limit) + extra / 256);
            let left = (extra % 256) as usize;
            if left > 0 {
                hist.iter_mut().step_by((256 / left).max(1)).take(left).for_each(|n| *n += 1);
            }
            let mut sum = 0;
            for (n, out) in hist.iter().zip(table) {
                sum += n;
                *out = to_u8(sum as f32 * scale);
            }
        }
        // Zones voisines et poids de la seconde, le long d'un axe.
        let near = |i: usize, size: usize| {
            let at = i as f32 * (1.0 / size as f32) - 0.5;
            let first = at.floor();
            ((first.max(0.0) as usize).min(N - 1), ((first + 1.0) as usize).min(N - 1), at - first)
        };
        let columns: Vec<_> = (0..w).map(|x| near(x, tw)).collect();
        let mut data = Vec::with_capacity(w * h);
        for (y, row) in self.data.chunks_exact(w).enumerate() {
            let (top, low, b) = near(y, th);
            let (top, low) = (&tables[top * N..][..N], &tables[low * N..][..N]);
            for (&v, &(left, right, a)) in row.iter().zip(&columns) {
                let mix = |t: &[[u8; 256]]| {
                    f32::from(t[left][usize::from(v)]) * (1.0 - a) + f32::from(t[right][usize::from(v)]) * a
                };
                data.push(to_u8(mix(top) * (1.0 - b) + mix(low) * b));
            }
        }
        Self { w, h, data }
    }

    /// Image transformée, de taille `w` × `h`, noire là où elle dépasse l'originale. `None` si `m` n'est pas inversible.
    pub fn warped(&self, m: &Affine, w: usize, h: usize) -> Option<Self> {
        let det = m[0] * m[4] - m[1] * m[3];
        if !det.is_finite() || det == 0.0 || m.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let d = 1.0 / det;
        let (a, b, c, e) = (m[4] * d, -m[1] * d, -m[3] * d, m[0] * d);
        let back = [a, b, -a * m[2] - b * m[5], c, e, -c * m[2] - e * m[5]].map(|v| v as f32);
        let (sw, sh) = (self.w as i64, self.h as i64);
        let at = |x: i64, y: i64| {
            if (0..sw).contains(&x) && (0..sh).contains(&y) {
                f32::from(self.data[y as usize * self.w + x as usize])
            } else {
                0.0
            }
        };
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            let (x0, y0) = (y as f32 * back[1] + back[2], y as f32 * back[4] + back[5]);
            for x in 0..w {
                let (sx, sy) = (x0 + back[0] * x as f32, y0 + back[3] * x as f32);
                let (fx, fy) = (sx.floor(), sy.floor());
                let (ix, iy, a, b) = (fx as i64, fy as i64, sx - fx, sy - fy);
                let (p, q, r, s) = if ix >= 0 && iy >= 0 && ix + 1 < sw && iy + 1 < sh {
                    let i = iy as usize * self.w + ix as usize;
                    let (top, low) = (&self.data[i..i + 2], &self.data[i + self.w..i + self.w + 2]);
                    (f32::from(top[0]), f32::from(top[1]), f32::from(low[0]), f32::from(low[1]))
                } else {
                    let (jx, jy) = (ix.saturating_add(1), iy.saturating_add(1));
                    (at(ix, iy), at(jx, iy), at(ix, jy), at(jx, jy))
                };
                let (top, low) = (p + a * (q - p), r + a * (s - r));
                data.push(to_u8(top + b * (low - top)));
            }
        }
        Some(Self { w, h, data })
    }

    /// Quantité de détails, après réduction à 100 × 90 : presque nulle si l'objectif est couvert.
    pub fn detail(&self) -> f64 {
        const SIZE: [usize; 2] = [100, 90];
        // Flou de 9 points : la table d'OpenCV.
        let kernel = [4.0_f32, 13.0, 30.0, 51.0, 60.0, 51.0, 30.0, 13.0, 4.0].map(|v| v / 256.0);
        let source: Vec<f32> = self.data.iter().map(|&v| f32::from(v)).collect();
        // Chaque axe est flouté et réduit à la fois : une somme pondérée de lignes, puis de colonnes.
        let weights = |from: usize, to: usize| -> Vec<Vec<(usize, f32)>> {
            let scale = from as f64 / to as f64;
            let cell = |i: usize| {
                let (start, end) = (i as f64 * scale, ((i + 1) as f64 * scale).min(from as f64));
                let mut all = vec![0.0_f32; from];
                for j in start.floor() as usize..(end.ceil() as usize).min(from) {
                    let part = ((j + 1) as f64).min(end) - (j as f64).max(start);
                    for (k, g) in kernel.iter().enumerate() {
                        all[mirror(j as isize + k as isize - 4, from)] += (part / (end - start)) as f32 * g;
                    }
                }
                all.into_iter().enumerate().filter(|(_, v)| *v != 0.0).collect()
            };
            (0..to).map(cell).collect()
        };
        let [tw, th] = SIZE;
        let across = weights(self.w, tw);
        let rows: Vec<f32> = source
            .chunks_exact(self.w)
            .flat_map(|row| across.iter().map(move |cell| cell.iter().map(|&(i, g)| row[i] * g).sum::<f32>()))
            .collect();
        let mut small = vec![0.0_f32; tw * th];
        for (cell, out) in weights(self.h, th).iter().zip(small.chunks_exact_mut(tw)) {
            for &(i, g) in cell {
                out.iter_mut().zip(&rows[i * tw..]).for_each(|(o, v)| *o += v * g);
            }
        }
        let at = |x: isize, y: isize| small[mirror(y, th) * tw + mirror(x, tw)];
        let mut sum = 0.0;
        for y in 0..th as isize {
            for x in 0..tw as isize {
                let around = at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1);
                sum += f64::from((around - 4.0 * at(x, y)).abs());
            }
        }
        sum / (tw * th) as f64
    }
}
