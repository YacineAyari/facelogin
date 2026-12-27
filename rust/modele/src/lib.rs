//! Lecteur des modèles de Facelogin, sans aucune dépendance : il ne sait faire que les calculs dont ils ont besoin.
//! Le format est produit par `convertir.py`. Un fichier abîmé est refusé au chargement, avant tout calcul.
#![allow(clippy::indexing_slicing)] // toutes les tailles sont vérifiées au chargement ; un écart arrêterait le calcul

mod kernels;
mod pool;
mod simd;

use kernels::{Add, After, Dense, Depthwise, MaxPool, Weights, TILE};
use pool::Pool;
use simd::Cpu;

/// Pourquoi un modèle est refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invalid(pub &'static str);

type Res<T> = Result<T, Invalid>;

/// Hauteur, largeur, canaux.
pub type Shape = [usize; 3];

const MAX_SIDE: usize = 4096;
const MAX_VALUES: usize = 1 << 26;

fn round8(n: usize) -> usize {
    (n + 7) / 8 * 8
}

/// Valeurs en mémoire, canaux arrondis à 8. L'image d'entrée, elle, est lue telle quelle.
fn stored([h, w, c]: Shape) -> usize {
    h * w * round8(c)
}

struct Window {
    size: [usize; 2],
    stride: [usize; 2],
    /// Points ajoutés en haut et à gauche.
    before: [usize; 2],
    fill: f32,
}

enum Kind {
    /// Chaque point de sortie lit un seul point d'entrée, ou toute l'entrée.
    Dense(Weights),
    /// La même chose, puis l'addition d'une autre image intermédiaire.
    DenseAdd(Weights, usize),
    Conv(Window, Weights),
    Depthwise(Window, Weights),
    Add(usize, Vec<f32>),
    MaxPool,
    Double,
    Widen,
    Sigmoid,
}

struct Op {
    kind: Kind,
    input: usize,
    output: usize,
}

impl Op {
    /// Peu de points mais beaucoup de canaux : mieux vaut répartir les canaux entre les cœurs que les points, pour que
    /// chacun ne lise que sa part des poids.
    fn spread(&self, shapes: &[Shape]) -> bool {
        spread(&self.kind, shapes[self.output])
    }
}

fn spread(kind: &Kind, [h, w, c]: Shape) -> bool {
    matches!(kind, Kind::Dense(_)) && h * w > 1 && h * w <= 64 && c >= 256 && c % 64 == 0
}

/// Un modèle prêt à calculer.
pub struct Model {
    ops: Vec<Op>,
    /// Pour chaque image intermédiaire (0 : l'entrée) : dimensions et mémoire occupée.
    values: Vec<(Shape, usize)>,
    slots: Vec<Vec<f32>>,
    scratch: Vec<f32>,
    outputs: Vec<usize>,
    pool: Pool,
    cpu: Cpu,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn u32(&mut self) -> Res<u32> {
        let head = self.0.get(..4).and_then(|b| b.try_into().ok()).ok_or(Invalid("fichier tronqué"))?;
        self.0 = &self.0[4..];
        Ok(u32::from_le_bytes(head))
    }

    fn size(&mut self, max: usize) -> Res<usize> {
        let n = self.u32()? as usize;
        if n > max {
            return Err(Invalid("dimension trop grande"));
        }
        Ok(n)
    }

    fn pair(&mut self, max: usize) -> Res<[usize; 2]> {
        Ok([self.size(max)?, self.size(max)?])
    }

    fn floats(&mut self, n: usize) -> Res<Vec<f32>> {
        if n > MAX_VALUES || self.0.len() < 4 * n {
            return Err(Invalid("fichier tronqué"));
        }
        let (head, rest) = self.0.split_at(4 * n);
        self.0 = rest;
        let values: Vec<f32> = head.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        if values.iter().all(|v| v.is_finite()) {
            Ok(values)
        } else {
            Err(Invalid("valeur non finie"))
        }
    }

    /// Une valeur par canal, complétée par des zéros.
    fn channels(&mut self, n: usize) -> Res<Vec<f32>> {
        let mut values = self.floats(n)?;
        values.resize(round8(n), 0.0);
        Ok(values)
    }
}

fn check(shape: Shape) -> Res<Shape> {
    if shape.iter().any(|&n| n == 0 || n > MAX_SIDE) || stored(shape) > MAX_VALUES {
        return Err(Invalid("dimensions invalides"));
    }
    Ok(shape)
}

impl Weights {
    fn read(r: &mut Reader<'_>, depth: usize, out: usize, data: Vec<f32>) -> Res<Self> {
        let bias = r.channels(out)?;
        let slope = r.floats(out)?;
        let after = After::new(&slope);
        let mut wide = slope;
        wide.resize(round8(out), 0.0);
        Ok(Self { depth, out: round8(out), data, bias, slope: wide, after })
    }
}

fn read_conv(r: &mut Reader<'_>, [h, w, c]: Shape) -> Res<(Kind, Shape)> {
    let depthwise = r.size(1)? == 1;
    let (size, stride, before, after) = (r.pair(64)?, r.pair(8)?, r.pair(32)?, r.pair(32)?);
    let out = r.size(MAX_SIDE)?;
    let fill = r.floats(1)?[0];
    let full = [h + before[0] + after[0], w + before[1] + after[1]];
    if size.contains(&0) || stride.contains(&0) || out == 0 || full[0] < size[0] || full[1] < size[1] {
        return Err(Invalid("convolution invalide"));
    }
    let side = |i: usize| (full[i] - size[i]) / stride[i] + 1;
    let shape = check([side(0), side(1), out])?;
    let window = Window { size, stride, before, fill };
    let area = size[0] * size[1];
    if depthwise {
        // Le calcul au bord suppose une ligne de zéros au plus de chaque côté.
        if out != c || size != [3, 3] || before.iter().chain(&after).any(|&n| n > 1) || fill != 0.0 {
            return Err(Invalid("convolution par canal non prise en charge"));
        }
        let raw = r.floats(area * c)?; // [canal][point]
        let mut data = vec![0.0; area * round8(c)];
        for (i, v) in raw.iter().enumerate() {
            let (channel, k) = (i / area, i % area);
            data[channel / 8 * 72 + k * 8 + channel % 8] = *v;
        }
        let weights = Weights::read(r, area, out, data)?;
        return Ok((Kind::Depthwise(window, weights), shape));
    }
    let depth = area * c;
    if depth.saturating_mul(round8(out)) > MAX_VALUES {
        return Err(Invalid("convolution trop grande"));
    }
    let raw = r.floats(depth * out)?; // [sortie][point][canal]
    let wide = round8(out);
    let mut data = vec![0.0; depth * wide];
    for (o, row) in raw.chunks_exact(depth).enumerate() {
        // Panneaux de 16 canaux, puis un de 8 s'il en reste.
        let first = o / 16 * 16;
        let width = if wide - first >= 16 { 16 } else { 8 };
        for (k, v) in row.iter().enumerate() {
            data[first * depth + k * width + (o - first)] = *v;
        }
    }
    let weights = Weights::read(r, depth, out, data)?;
    let plain = before == [0, 0] && after == [0, 0];
    let point = size == [1, 1] && stride == [1, 1];
    let whole = size == [h, w] && c % 8 == 0;
    let kind = if plain && (point || whole) { Kind::Dense(weights) } else { Kind::Conv(window, weights) };
    Ok((kind, shape))
}

impl Model {
    /// Lit un modèle. `threads` : nombre de cœurs à utiliser.
    pub fn load(file: &[u8], threads: usize) -> Res<Self> {
        Self::load_sized(file, threads, None)
    }

    /// Comme `load`, pour une image de hauteur et largeur données au lieu de celles prévues par le fichier.
    pub fn load_sized(file: &[u8], threads: usize, sides: Option<[usize; 2]>) -> Res<Self> {
        let mut r = Reader(file.strip_prefix(b"FLMODEL1").ok_or(Invalid("ce n'est pas un modèle Facelogin"))?);
        let [h, w, c] = [r.size(MAX_SIDE)?, r.size(MAX_SIDE)?, r.size(MAX_SIDE)?];
        let [h, w] = sides.unwrap_or([h, w]);
        let input = check([h, w, c])?;
        let (count, outs) = (r.size(1000)?, r.size(100)?);
        let mut shapes = vec![input];
        let mut kinds = Vec::new();
        for _ in 0..count {
            let kind = r.u32()?;
            let from = r.size(shapes.len() - 1)?;
            let shape @ [h, w, c] = shapes[from];
            let (kind, shape) = match kind {
                0 => read_conv(&mut r, shape)?,
                1 => {
                    let other = r.size(shapes.len() - 1)?;
                    if shapes[other] != shape || other == 0 {
                        return Err(Invalid("addition de tailles différentes"));
                    }
                    (Kind::Add(other, r.channels(c)?), shape)
                }
                2 => (Kind::MaxPool, check([h / 2, w / 2, c])?),
                3 => (Kind::Double, check([h * 2, w * 2, c])?),
                4 => {
                    let wide = r.size(MAX_SIDE)?;
                    if wide < c {
                        return Err(Invalid("élargissement invalide"));
                    }
                    (Kind::Widen, check([h, w, wide])?)
                }
                5 => (Kind::Sigmoid, shape),
                _ => return Err(Invalid("opération inconnue")),
            };
            if from == 0 && shapes[0][2] % 8 != 0 && !matches!(kind, Kind::Conv(..)) {
                return Err(Invalid("la première opération doit être une convolution"));
            }
            shapes.push(shape);
            kinds.push((Some(kind), from));
        }
        let outputs = (0..outs).map(|_| r.size(shapes.len() - 1)).collect::<Res<Vec<_>>>()?;
        if !r.0.is_empty() {
            return Err(Invalid("données en trop"));
        }
        if outputs.contains(&0) {
            return Err(Invalid("résultat invalide"));
        }
        Self::merge(&shapes, &mut kinds, &outputs);
        Ok(Self::plan(shapes, kinds, outputs, threads))
    }

    /// Confie une addition à la convolution juste avant elle : un passage en mémoire de moins. L'image intermédiaire
    /// qui disparaît garde son numéro, sans être calculée (`None`).
    fn merge(shapes: &[Shape], kinds: &mut [(Option<Kind>, usize)], outputs: &[usize]) {
        let mut uses = vec![0; shapes.len()];
        for (kind, input) in kinds.iter() {
            uses[*input] += 1;
            if let Some(Kind::Add(other, _)) = kind {
                uses[*other] += 1;
            }
        }
        for i in 1..kinds.len() {
            let (before, here) = kinds.split_at_mut(i);
            let (dense, from) = &mut before[i - 1];
            let (add, input) = &mut here[0];
            let Some(Kind::Add(other, slope)) = add else { continue };
            // `i` : numéro du résultat de l'opération juste avant.
            let kept = if *input == i { *other } else { *input };
            let point = shapes[i][0] * shapes[i][1] > 1;
            if (*input != i && *other != i) || kept == i || uses[i] != 1 || outputs.contains(&i) || !point {
                continue;
            }
            match dense.take() {
                Some(Kind::Dense(mut weights)) if weights.after == After::Nothing => {
                    weights.after = After::new(&slope[..shapes[i][2]]);
                    weights.slope = std::mem::take(slope);
                    *add = Some(Kind::DenseAdd(weights, kept));
                    *input = *from;
                }
                other => *dense = other,
            }
        }
    }

    /// Réutilise la mémoire des images intermédiaires devenues inutiles : moins de mémoire, et un cache plus efficace.
    fn plan(shapes: Vec<Shape>, kinds: Vec<(Option<Kind>, usize)>, outputs: Vec<usize>, threads: usize) -> Self {
        let second = |kind: &Kind| match kind {
            Kind::Add(other, _) | Kind::DenseAdd(_, other) => Some(*other),
            _ => None,
        };
        let mut last = vec![0; shapes.len()];
        for (i, (kind, input)) in kinds.iter().enumerate() {
            let Some(kind) = kind else { continue };
            last[*input] = i;
            if let Some(other) = second(kind) {
                last[other] = i;
            }
        }
        for &o in &outputs {
            last[o] = usize::MAX;
        }
        let mut slots: Vec<usize> = Vec::new();
        let mut free: Vec<usize> = Vec::new();
        let mut place = vec![usize::MAX; shapes.len()];
        let mut ops = Vec::new();
        for (i, (kind, input)) in kinds.into_iter().enumerate() {
            let Some(kind) = kind else { continue };
            let need = stored(shapes[i + 1]);
            // La plus petite mémoire libre qui suffit, sinon la plus grande, agrandie.
            let best = free.iter().enumerate().min_by_key(|(_, &s)| (slots[s] < need, slots[s].abs_diff(need)));
            let slot = match best.map(|(at, _)| at) {
                Some(at) => free.swap_remove(at),
                None => {
                    slots.push(0);
                    slots.len() - 1
                }
            };
            slots[slot] = slots[slot].max(need);
            place[i + 1] = slot;
            let other = second(&kind).filter(|&o| o != input);
            free.extend(other.into_iter().chain([input]).filter(|&v| v > 0 && last[v] == i).map(|v| place[v]));
            if last[i + 1] == 0 {
                free.push(slot); // résultat jamais lu
            }
            ops.push(Op { kind, input, output: i + 1 });
        }
        let widest = ops.iter().map(|op| if op.spread(&shapes) { stored(shapes[op.output]) } else { 0 });
        Self {
            scratch: vec![0.0; widest.max().unwrap_or(0)],
            ops,
            values: shapes.into_iter().zip(place).collect(),
            slots: slots.into_iter().map(|n| vec![0.0; n]).collect(),
            outputs,
            pool: Pool::new(threads),
            cpu: Cpu::detect(),
        }
    }

    /// Dimensions de l'image attendue.
    pub fn input(&self) -> Shape {
        self.values[0].0
    }

    /// Dimensions de chaque résultat.
    pub fn outputs(&self) -> Vec<Shape> {
        self.outputs.iter().map(|&o| self.values[o].0).collect()
    }

    /// N'utilise pas les instructions rapides du processeur (essais).
    pub fn plain(&mut self) {
        self.cpu = Cpu::Plain;
    }

    /// Calcule les résultats pour une image rangée ligne par ligne, point par point.
    pub fn run(&mut self, image: &[f32]) -> Res<Vec<Vec<f32>>> {
        if image.len() != self.input().iter().product() {
            return Err(Invalid("image de mauvaise taille"));
        }
        for op in &self.ops {
            let (to, slot) = self.values[op.output];
            let mut memory = std::mem::take(&mut self.slots[slot]);
            let get = |v: usize| {
                let (shape, slot) = self.values[v];
                if v == 0 {
                    image
                } else {
                    &self.slots[slot][..stored(shape)]
                }
            };
            let from = self.values[op.input].0;
            let out = &mut memory[..stored(to)];
            step(&mut self.pool, self.cpu, &op.kind, (get(op.input), from), &get, (out, to), &mut self.scratch);
            self.slots[slot] = memory;
        }
        let read = |&o: &usize| {
            let (shape, slot) = self.values[o];
            let points = self.slots[slot][..stored(shape)].chunks_exact(round8(shape[2]));
            points.flat_map(|p| &p[..shape[2]]).copied().collect()
        };
        Ok(self.outputs.iter().map(read).collect())
    }
}

/// Lignes par part, pour que chacune vaille la peine d'être confiée à un autre cœur.
fn share(rows: usize, work: usize, threads: usize) -> usize {
    const WORTH: usize = 60_000;
    let parts = (work / WORTH).clamp(1, threads * 3);
    (rows + parts - 1) / parts
}

fn step<'a>(
    pool: &mut Pool,
    cpu: Cpu,
    kind: &'a Kind,
    (input, [h, w, c]): (&'a [f32], Shape),
    get: &dyn Fn(usize) -> &'a [f32],
    (out, [oh, ow, oc]): (&mut [f32], Shape),
    scratch: &mut [f32],
) {
    let (c8, o8) = (round8(c), round8(oc));
    let (row, line) = (w * c8, ow * o8);
    let threads = pool.threads();
    match kind {
        Kind::Dense(weights) if oh * ow == 1 => {
            let size = share(o8.div_ceil(16), weights.data.len() * 2, threads) * 16;
            pool.chunks(out, size, |i, out| {
                let (width, run) = (out.len(), weights.depth);
                cpu.run(Dense { input, starts: &[0], run, stride: 0, weights, from: i * size, plus: &[], out, width });
            });
        }
        Kind::Dense(weights) if threads > 1 && spread(kind, [oh, ow, oc]) => {
            const WIDTH: usize = 64;
            let (run, points) = (weights.depth, oh * ow);
            let scratch = &mut scratch[..out.len()];
            pool.chunks(scratch, WIDTH * points, |i, out| {
                let from = i * WIDTH;
                cpu.run(Dense { input, starts: &[0], run, stride: c8, weights, from, plus: &[], out, width: WIDTH });
            });
            for (p, out) in out.chunks_exact_mut(o8).enumerate() {
                for (to, from) in out.chunks_exact_mut(WIDTH).zip(scratch.chunks_exact(WIDTH * points)) {
                    to.copy_from_slice(&from[p * WIDTH..][..WIDTH]);
                }
            }
        }
        Kind::Dense(weights) | Kind::DenseAdd(weights, _) => {
            let plus = if let Kind::DenseAdd(_, other) = kind { get(*other) } else { &[] };
            let tiles = (oh * ow).div_ceil(TILE);
            let size = share(tiles, oh * ow * weights.data.len(), threads) * TILE;
            let run = weights.depth;
            pool.chunks(out, size * o8, |i, out| {
                let plus = if plus.is_empty() { plus } else { &plus[i * size * o8..][..out.len()] };
                let input = &input[i * size * c8..];
                cpu.run(Dense { input, starts: &[0], run, stride: c8, weights, from: 0, plus, out, width: o8 });
            });
        }
        Kind::Conv(window, weights) => {
            let size = share(oh, oh * ow * weights.data.len(), threads);
            // Écart entre deux points de l'entrée.
            let pitch = input.len() / (h * w);
            let run = window.size[1] * c;
            // Lecture directe si les canaux se suivent sans trou, pour les points dont la fenêtre reste dans l'image.
            let (left, right) = if pitch == c { inside(window, 1, ow, w) } else { (0, 0) };
            let (top, bottom) = inside(window, 0, oh, h);
            pool.chunks(out, size * line, |i, out| {
                let mut points = vec![window.fill; TILE * weights.depth];
                let stride = window.stride[1] * c;
                for (y, out) in out.chunks_exact_mut(line).enumerate() {
                    let y = i * size + y;
                    let direct = if (top..bottom).contains(&y) { left..right } else { 0..0 };
                    for part in [0..direct.start, direct.end..ow] {
                        for first in part.clone().step_by(TILE) {
                            let end = (first + TILE).min(part.end);
                            for (x, point) in (first..end).zip(points.chunks_exact_mut(weights.depth)) {
                                gather(window, (input, [h, w, c], pitch), y, x, point);
                            }
                            let (input, out) = (&points[..], &mut out[first * o8..end * o8]);
                            let run = weights.depth;
                            cpu.run(Dense {
                                input,
                                starts: &[0],
                                run,
                                stride: run,
                                weights,
                                from: 0,
                                plus: &[],
                                out,
                                width: o8,
                            });
                        }
                    }
                    if !direct.is_empty() {
                        let corner = (y * window.stride[0] - window.before[0]) * w * c
                            + (direct.start * window.stride[1] - window.before[1]) * c;
                        let starts: Vec<usize> = (0..window.size[0]).map(|k| corner + k * w * c).collect();
                        let out = &mut out[direct.start * o8..direct.end * o8];
                        cpu.run(Dense {
                            input,
                            starts: &starts,
                            run,
                            stride,
                            weights,
                            from: 0,
                            plus: &[],
                            out,
                            width: o8,
                        });
                    }
                }
            });
        }
        Kind::Depthwise(window, weights) => {
            let zeros = vec![0.0; row];
            let size = share(oh, oh * ow * weights.data.len(), threads);
            pool.chunks(out, size * line, |i, out| {
                for (y, out) in out.chunks_exact_mut(line).enumerate() {
                    let top = (i * size + y) * window.stride[0];
                    let rows = [0, 1, 2].map(|k| {
                        let y = (top + k).wrapping_sub(window.before[0]);
                        if y < h {
                            &input[y * row..][..row]
                        } else {
                            &zeros[..]
                        }
                    });
                    depthwise_row(cpu, window, weights, rows, out);
                }
            });
        }
        Kind::Add(other, slope) => {
            let other = get(*other);
            let size = share(oh, out.len(), threads) * line;
            pool.chunks(out, size, |i, out| {
                let part = i * size..i * size + out.len();
                cpu.run(Add { a: &input[part.clone()], b: &other[part], slope, out });
            });
        }
        Kind::MaxPool => {
            let size = share(oh, out.len() * 4, threads);
            pool.chunks(out, size * line, |i, out| {
                for (y, out) in out.chunks_exact_mut(line).enumerate() {
                    let top = 2 * (i * size + y) * row;
                    cpu.run(MaxPool { rows: [&input[top..][..row], &input[top + row..][..row]], channels: c8, out });
                }
            });
        }
        Kind::Double => {
            for (y, out) in out.chunks_exact_mut(line).enumerate() {
                let input = input[y / 2 * row..][..row].chunks_exact(c8);
                for (from, to) in input.zip(out.chunks_exact_mut(2 * c8)) {
                    to[..c8].copy_from_slice(from);
                    to[c8..].copy_from_slice(from);
                }
            }
        }
        Kind::Widen => {
            for (from, to) in input.chunks_exact(c8).zip(out.chunks_exact_mut(o8)) {
                to[..c].copy_from_slice(&from[..c]);
                to[c..].fill(0.0);
            }
        }
        Kind::Sigmoid => {
            for (from, to) in input.chunks_exact(c8).zip(out.chunks_exact_mut(c8)) {
                for (from, to) in from[..c].iter().zip(to) {
                    *to = 1.0 / (1.0 + (-from).exp());
                }
            }
        }
    }
}

/// Points de sortie dont la fenêtre ne dépasse pas l'image, le long de l'axe donné.
fn inside(window: &Window, axis: usize, points: usize, len: usize) -> (usize, usize) {
    let (size, stride, before) = (window.size[axis], window.stride[axis], window.before[axis]);
    let first = before.div_ceil(stride).min(points);
    let end = if len + before < size { 0 } else { ((len + before - size) / stride + 1).min(points) };
    (first, end.max(first))
}

/// Recopie les points lus pour calculer la sortie (y, x), avec la valeur de remplissage hors de l'image.
fn gather(window: &Window, (input, [h, w, c], pitch): (&[f32], Shape, usize), y: usize, x: usize, point: &mut [f32]) {
    for (k, to) in point.chunks_exact_mut(c).enumerate() {
        let y = (y * window.stride[0] + k / window.size[1]).wrapping_sub(window.before[0]);
        let x = (x * window.stride[1] + k % window.size[1]).wrapping_sub(window.before[1]);
        if y < h && x < w {
            to.copy_from_slice(&input[(y * w + x) * pitch..][..c]);
        } else {
            to.fill(window.fill);
        }
    }
}

/// Une ligne de sortie : les points dont la lecture dépasse l'image à part, puis tous les autres d'un coup.
fn depthwise_row(cpu: Cpu, window: &Window, weights: &Weights, rows: [&[f32]; 3], out: &mut [f32]) {
    let c = weights.out;
    let (w, stride, before) = (rows[0].len() / c, window.stride[1], window.before[1]);
    let points = out.len() / c;
    let (first, end) = inside(window, 1, points, w);
    for x in (0..first).chain(end..points) {
        let mut near = vec![0.0; 9 * c];
        for (k, to) in near.chunks_exact_mut(c).enumerate() {
            let x = (x * stride + k % 3).wrapping_sub(before);
            if x < w {
                to.copy_from_slice(&rows[k / 3][x * c..][..c]);
            }
        }
        let rows = [&near[..3 * c], &near[3 * c..6 * c], &near[6 * c..]];
        cpu.run(Depthwise { rows, step: 0, weights, out: &mut out[x * c..][..c] });
    }
    if first < end {
        let rows = rows.map(|row| &row[(first * stride - before) * c..]);
        cpu.run(Depthwise { rows, step: stride * c, weights, out: &mut out[first * c..end * c] });
    }
}
