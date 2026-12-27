//! Les calculs. Une image intermédiaire est rangée ligne par ligne, point par point, avec un nombre de canaux arrondi
//! au multiple de 8 supérieur : il n'y a donc jamais de reste à traiter à part.
use crate::simd::{Kernel, Simd};

/// Points calculés à la fois : 6 points × 16 canaux occupent 12 des 16 registres AVX2.
pub const TILE: usize = 6;
/// Points traités avant de passer aux canaux suivants, pour que l'entrée reste dans le cache.
const BLOCK: usize = 8 * TILE;

#[inline(always)]
fn at(x: &[f32], i: usize) -> &[f32; 8] {
    match x[i..i + 8].try_into() {
        Ok(x) => x,
        Err(_) => unreachable!(),
    }
}

#[inline(always)]
fn at_mut(x: &mut [f32], i: usize) -> &mut [f32; 8] {
    match (&mut x[i..i + 8]).try_into() {
        Ok(x) => x,
        Err(_) => unreachable!(),
    }
}

/// Ce qui suit une convolution ou une addition.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum After {
    Nothing,
    /// Les valeurs négatives deviennent nulles.
    Zero,
    /// Les valeurs négatives sont multipliées par une pente propre au canal.
    Slope,
}

impl After {
    pub fn new(slope: &[f32]) -> Self {
        if slope.iter().all(|&s| s == 1.0) {
            Self::Nothing
        } else if slope.iter().all(|&s| s == 0.0) {
            Self::Zero
        } else {
            Self::Slope
        }
    }

    #[inline(always)]
    fn apply<S: Simd>(self, s: S, x: S::V, slope: S::V) -> S::V {
        match self {
            Self::Nothing => x,
            Self::Zero => s.max(x, s.splat(0.0)),
            Self::Slope => s.leaky(x, slope),
        }
    }
}

/// Poids d'une convolution, rangés dans l'ordre où le calcul les lit.
pub struct Weights {
    /// Valeurs lues par point.
    pub depth: usize,
    /// Canaux de sortie, arrondis à 8.
    pub out: usize,
    pub data: Vec<f32>,
    pub bias: Vec<f32>,
    pub slope: Vec<f32>,
    pub after: After,
}

/// Produit de points par les poids, pour les canaux `from..from + width`.
pub struct Dense<'a> {
    pub input: &'a [f32],
    /// Un point est fait de plusieurs suites de `run` valeurs, qui commencent ici pour le premier point…
    pub starts: &'a [usize],
    pub run: usize,
    /// … et `stride` valeurs plus loin pour le point suivant.
    pub stride: usize,
    pub weights: &'a Weights,
    pub from: usize,
    /// À ajouter au résultat, rangé comme lui ; vide s'il n'y a rien à ajouter.
    pub plus: &'a [f32],
    pub out: &'a mut [f32],
    /// Canaux par point dans `out`.
    pub width: usize,
}

impl Kernel for Dense<'_> {
    #[inline(always)]
    fn run<S: Simd>(self, s: S) {
        let points = self.out.len() / self.width;
        let last = self.starts.iter().max().map_or(0, |m| m + points.saturating_sub(1) * self.stride + self.run);
        assert!(last <= self.input.len() && self.starts.len() * self.run == self.weights.depth);
        assert!(self.plus.is_empty() || self.plus.len() == self.out.len());
        match self.weights.after {
            After::Nothing => dense::<S, 0>(s, self, points),
            After::Zero => dense::<S, 1>(s, self, points),
            After::Slope => dense::<S, 2>(s, self, points),
        }
    }
}

#[inline(always)]
fn after<const A: u8>() -> After {
    match A {
        0 => After::Nothing,
        1 => After::Zero,
        _ => After::Slope,
    }
}

#[inline(always)]
fn dense<S: Simd, const A: u8>(s: S, mut d: Dense<'_>, points: usize) {
    for first in (0..points).step_by(BLOCK) {
        let end = (first + BLOCK).min(points);
        let mut c = 0;
        while c < d.width {
            if d.width - c >= 16 {
                dense_panel::<S, 2, A>(s, &mut d, first, end, c);
                c += 16;
            } else {
                dense_panel::<S, 1, A>(s, &mut d, first, end, c);
                c += 8;
            }
        }
    }
}

#[inline(always)]
fn dense_panel<S: Simd, const N: usize, const A: u8>(s: S, d: &mut Dense<'_>, mut p: usize, end: usize, c: usize) {
    while p < end {
        let n = (end - p).min(TILE);
        match n {
            6 => dense_tile::<S, 6, N, A>(s, d, p, c),
            5 => dense_tile::<S, 5, N, A>(s, d, p, c),
            4 => dense_tile::<S, 4, N, A>(s, d, p, c),
            3 => dense_tile::<S, 3, N, A>(s, d, p, c),
            2 => dense_tile::<S, 2, N, A>(s, d, p, c),
            _ => dense_tile::<S, 1, N, A>(s, d, p, c),
        }
        p += n;
    }
}

/// `R` points à partir de `p`, `N` × 8 canaux à partir de `c`.
#[inline(always)]
fn dense_tile<S: Simd, const R: usize, const N: usize, const A: u8>(s: S, d: &mut Dense<'_>, p: usize, c: usize) {
    let (w, first) = (d.weights, d.from + c);
    let data = &w.data[first * w.depth..][..w.depth * 8 * N];
    let (bias, slope) = (&w.bias[first..][..8 * N], &w.slope[first..][..8 * N]);
    let mut acc = [[s.splat(0.0); N]; R];
    for (r, row) in acc.iter_mut().enumerate() {
        for (n, v) in row.iter_mut().enumerate() {
            *v = s.load(at(bias, 8 * n));
            if !d.plus.is_empty() {
                *v = s.add(*v, s.load(at(d.plus, (p + r) * d.width + c + 8 * n)));
            }
        }
    }
    for (start, data) in d.starts.iter().zip(data.chunks_exact(d.run * 8 * N)) {
        // Vérifie une fois pour toutes les indices lus ci-dessous.
        let input = &d.input[start + p * d.stride..][..(R - 1) * d.stride + d.run];
        for (k, w) in data.chunks_exact(8 * N).enumerate() {
            let mut ws = [s.splat(0.0); N];
            for (n, v) in ws.iter_mut().enumerate() {
                *v = s.load(at(w, 8 * n));
            }
            for (r, row) in acc.iter_mut().enumerate() {
                // SAFETY: `r < R` et `k < run`, donc l'indice est inférieur à `(R - 1) * stride + run`, la longueur
                // de `input`.
                let x = s.splat(unsafe { *input.get_unchecked(r * d.stride + k) });
                for (v, w) in row.iter_mut().zip(ws) {
                    *v = s.fma(x, w, *v);
                }
            }
        }
    }
    for (r, row) in acc.iter().enumerate() {
        for (n, v) in row.iter().enumerate() {
            let v = after::<A>().apply(s, *v, s.load(at(slope, 8 * n)));
            s.store(v, at_mut(d.out, (p + r) * d.width + c + 8 * n));
        }
    }
}

/// Convolution canal par canal, 3×3, d'une suite de points d'une ligne de sortie.
pub struct Depthwise<'a> {
    /// Les 3 lignes lues, à partir du premier point.
    pub rows: [&'a [f32]; 3],
    /// Écart entre deux points de sortie, dans l'entrée.
    pub step: usize,
    pub weights: &'a Weights,
    pub out: &'a mut [f32],
}

impl Kernel for Depthwise<'_> {
    #[inline(always)]
    fn run<S: Simd>(self, s: S) {
        match self.weights.after {
            After::Nothing => depthwise::<S, 0>(s, self),
            After::Zero => depthwise::<S, 1>(s, self),
            After::Slope => depthwise::<S, 2>(s, self),
        }
    }
}

#[inline(always)]
fn depthwise<S: Simd, const A: u8>(s: S, d: Depthwise<'_>) {
    let Depthwise { rows, step, weights: w, out } = d;
    let c = w.out;
    // Assez peu de points à la fois pour que les 3 lignes restent dans le cache le plus rapide.
    let some = (2048 / c).max(2);
    for (part, out) in out.chunks_mut(some * c).enumerate() {
        let points = out.len() / c;
        let need = (points - 1) * step + 3 * c;
        let rows = rows.map(|row| &row[part * some * step..][..need]);
        let blocks = w.data.chunks_exact(72).zip(w.bias.chunks_exact(8).zip(w.slope.chunks_exact(8)));
        for (block, (data, (bias, slope))) in blocks.enumerate() {
            let mut ws = [s.splat(0.0); 9];
            for (i, v) in ws.iter_mut().enumerate() {
                *v = s.load(at(data, 8 * i));
            }
            let (bias, slope) = (s.load(at(bias, 0)), s.load(at(slope, 0)));
            assert!(block * 8 + 8 <= c);
            for (p, out) in out.chunks_exact_mut(c).enumerate() {
                let i = p * step + block * 8;
                let mut sums = [bias, s.splat(0.0), s.splat(0.0)];
                for x in 0..3 {
                    for (y, sum) in sums.iter_mut().enumerate() {
                        // SAFETY: `p < points`, `x < 3` et `block * 8 + 8 <= c`, donc l'indice + 8 ne dépasse pas
                        // `need`, la longueur de chaque ligne.
                        let v = unsafe { s.read(rows[y], i + x * c) };
                        *sum = s.fma(v, ws[3 * y + x], *sum);
                    }
                }
                let sum = s.add(s.add(sums[0], sums[1]), sums[2]);
                s.store(after::<A>().apply(s, sum, slope), at_mut(out, block * 8));
            }
        }
    }
}

/// a + b, puis pente par canal.
pub struct Add<'a> {
    pub a: &'a [f32],
    pub b: &'a [f32],
    pub slope: &'a [f32],
    pub out: &'a mut [f32],
}

impl Kernel for Add<'_> {
    #[inline(always)]
    fn run<S: Simd>(self, s: S) {
        let c = self.slope.len();
        for ((a, b), out) in self.a.chunks_exact(c).zip(self.b.chunks_exact(c)).zip(self.out.chunks_exact_mut(c)) {
            for i in (0..c).step_by(8) {
                let sum = s.add(s.load(at(a, i)), s.load(at(b, i)));
                s.store(s.leaky(sum, s.load(at(self.slope, i))), at_mut(out, i));
            }
        }
    }
}

/// Maximum de chaque carré de 2×2, pour une ligne de sortie.
pub struct MaxPool<'a> {
    pub rows: [&'a [f32]; 2],
    pub channels: usize,
    pub out: &'a mut [f32],
}

impl Kernel for MaxPool<'_> {
    #[inline(always)]
    fn run<S: Simd>(self, s: S) {
        let c = self.channels;
        let rows = self.rows[0].chunks_exact(2 * c).zip(self.rows[1].chunks_exact(2 * c));
        for ((top, low), out) in rows.zip(self.out.chunks_exact_mut(c)) {
            for i in (0..c).step_by(8) {
                let a = s.max(s.load(at(top, i)), s.load(at(top, i + c)));
                let b = s.max(s.load(at(low, i)), s.load(at(low, i + c)));
                s.store(s.max(a, b), at_mut(out, i));
            }
        }
    }
}
