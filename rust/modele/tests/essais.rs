//! Compare le lecteur à un calcul naïf, sur des modèles tirés au hasard, et lui donne des fichiers abîmés.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, missing_docs)]
use facelogin_modele::Model;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick(&mut self, from: usize, to: usize) -> usize {
        from + (self.next() % (to - from + 1) as u64) as usize
    }
    fn real(&mut self) -> f32 {
        (self.next() % 20001) as f32 / 10000.0 - 1.0
    }
}

type Image = (usize, usize, usize, Vec<f64>);

fn put(file: &mut Vec<u8>, values: &[usize]) {
    values.iter().for_each(|&v| file.extend((v as u32).to_le_bytes()));
}

fn floats(rng: &mut Rng, file: &mut Vec<u8>, n: usize) -> Vec<f64> {
    let values: Vec<f32> = (0..n).map(|_| rng.real()).collect();
    values.iter().for_each(|v| file.extend(v.to_le_bytes()));
    values.into_iter().map(f64::from).collect()
}

/// Pentes : aucune, nulles ou quelconques.
fn slopes(rng: &mut Rng, file: &mut Vec<u8>, n: usize) -> Vec<f64> {
    let kind = rng.pick(0, 2);
    let values: Vec<f32> = (0..n).map(|_| [1.0, 0.0, rng.real()][kind]).collect();
    values.iter().for_each(|v| file.extend(v.to_le_bytes()));
    values.into_iter().map(f64::from).collect()
}

fn bend(x: f64, slope: f64) -> f64 {
    if x > 0.0 {
        x
    } else {
        x * slope
    }
}

/// Un modèle au hasard, une entrée, et ce que chaque opération doit donner.
fn random(rng: &mut Rng) -> (Vec<u8>, Vec<f32>, Vec<Image>) {
    let (h, w, c) = (rng.pick(1, 20), rng.pick(1, 20), [1, 3, 8, 16][rng.pick(0, 3)]);
    let input: Vec<f32> = (0..h * w * c).map(|_| rng.real()).collect();
    let mut images: Vec<Image> = vec![(h, w, c, input.iter().map(|&v| f64::from(v)).collect())];
    let (mut body, mut count) = (Vec::new(), 0);
    let wanted = rng.pick(1, 7);
    while count < wanted {
        let from = if rng.pick(0, 3) > 0 { images.len() - 1 } else { rng.pick(0, images.len() - 1) };
        let (h, w, c, x) = images[from].clone();
        let kind = if from == 0 { 0 } else { rng.pick(0, 7) };
        let mut op = Vec::new();
        let next: Image = match kind {
            1 | 6 => {
                let same = |i: &usize| (images[*i].0, images[*i].1, images[*i].2) == (h, w, c);
                let Some(other) = (1..images.len()).filter(same).nth(rng.pick(0, 1)) else { continue };
                put(&mut op, &[1, from, other]);
                let s = slopes(rng, &mut op, c);
                let y = &images[other].3;
                (h, w, c, x.iter().zip(y).enumerate().map(|(i, (a, b))| bend(a + b, s[i % c])).collect())
            }
            2 if h > 1 && w > 1 => {
                put(&mut op, &[2, from]);
                let mut out = Vec::new();
                for i in 0..(h / 2) * (w / 2) * c {
                    let (y, z, k) = (i / c / (w / 2) * 2, i / c % (w / 2) * 2, i % c);
                    let at = |a: usize, b: usize| x[((y + a) * w + z + b) * c + k];
                    out.push(at(0, 0).max(at(0, 1)).max(at(1, 0)).max(at(1, 1)));
                }
                (h / 2, w / 2, c, out)
            }
            3 if h * w < 500 => {
                put(&mut op, &[3, from]);
                let at = |i: usize| x[(i / c / (2 * w) / 2 * w + i / c % (2 * w) / 2) * c + i % c];
                (2 * h, 2 * w, c, (0..4 * h * w * c).map(at).collect())
            }
            4 => {
                let wide = c + rng.pick(0, 20);
                put(&mut op, &[4, from, wide]);
                let at = |i: usize| if i % wide < c { x[i / wide * c + i % wide] } else { 0.0 };
                (h, w, wide, (0..h * w * wide).map(at).collect())
            }
            5 => {
                put(&mut op, &[5, from]);
                (h, w, c, x.iter().map(|v| 1.0 / (1.0 + (-v).exp())).collect())
            }
            _ => {
                let depthwise = rng.pick(0, 2) == 0;
                let whole = !depthwise && h * w <= 100 && h.max(w) <= 64 && rng.pick(0, 5) == 0;
                let side = |rng: &mut Rng| if depthwise { 3 } else { [1, 1, 2, 3][rng.pick(0, 3)] };
                let (kh, kw) = if whole { (h, w) } else { (side(rng), side(rng)) };
                let same = if rng.pick(0, 1) == 0 { 1 } else { 2 };
                let (sh, sw) = if whole { (1, 1) } else { (same, rng.pick(1, 2)) };
                let pad: Vec<usize> = (0..4).map(|_| if whole || kh * kw == 1 { 0 } else { rng.pick(0, 1) }).collect();
                // Refusé exprès : l'image d'entrée n'est lue telle quelle que par une vraie convolution.
                let direct = from == 0 && c % 8 != 0 && (depthwise || kh * kw == 1);
                if direct || h + pad[0] + pad[2] < kh || w + pad[1] + pad[3] < kw {
                    continue;
                }
                let o = if depthwise { c } else { [1, 5, 8, 16, 24, 40, 320][rng.pick(0, 6)] };
                put(&mut op, &[0, from, usize::from(depthwise), kh, kw, sh, sw, pad[0], pad[1], pad[2], pad[3], o]);
                let fill = if depthwise { 0.0 } else { rng.real() };
                op.extend(fill.to_le_bytes());
                let each = if depthwise { 1 } else { c };
                let weights = floats(rng, &mut op, o * kh * kw * each);
                let (bias, s) = (floats(rng, &mut op, o), slopes(rng, &mut op, o));
                let (oh, ow) = ((h + pad[0] + pad[2] - kh) / sh + 1, (w + pad[1] + pad[3] - kw) / sw + 1);
                let mut out = Vec::new();
                for i in 0..oh * ow * o {
                    let (y, z, k) = (i / o / ow, i / o % ow, i % o);
                    let mut sum = bias[k];
                    for j in 0..kh * kw * each {
                        let a = (y * sh + j / each / kw).wrapping_sub(pad[0]);
                        let b = (z * sw + j / each % kw).wrapping_sub(pad[1]);
                        let channel = if depthwise { k } else { j % c };
                        let v = if a < h && b < w { x[(a * w + b) * c + channel] } else { f64::from(fill) };
                        sum += v * weights[k * kh * kw * each + j];
                    }
                    out.push(bend(sum, s[k]));
                }
                (oh, ow, o, out)
            }
        };
        body.extend(op);
        images.push(next);
        count += 1;
    }
    // Certains résultats seulement : les autres peuvent être fusionnés ou leur mémoire réutilisée.
    let mut outputs: Vec<usize> = (1..images.len() - 1).filter(|_| rng.pick(0, 3) == 0).collect();
    outputs.push(images.len() - 1);
    let mut file = b"FLMODEL1".to_vec();
    put(&mut file, &[h, w, c, count, outputs.len()]);
    file.extend(body);
    put(&mut file, &outputs);
    (file, input, outputs.into_iter().map(|o| images[o].clone()).collect())
}

fn seed(n: u64) -> Rng {
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64;
    let seed = std::env::var("GRAINE").map_or(time, |s| s.parse().unwrap()) ^ n << 40 | 1;
    println!("graine {seed}");
    Rng(seed)
}

#[test]
fn comme_le_calcul_naif() {
    let mut rng = seed(1);
    for turn in 0..4000 {
        let (file, input, wanted) = random(&mut rng);
        for (threads, plain) in [(1, false), (3, false), (1, true)] {
            let mut model = Model::load(&file, threads).unwrap();
            if plain {
                model.plain();
            }
            // Deux fois : la mémoire réutilisée ne doit rien garder du calcul précédent.
            for _ in 0..2 {
                let got = model.run(&input).unwrap();
                assert_eq!(model.outputs(), wanted.iter().map(|i| [i.0, i.1, i.2]).collect::<Vec<_>>());
                for (got, (_, _, _, wanted)) in got.iter().zip(&wanted) {
                    let size = wanted.iter().fold(1.0_f64, |m, v| m.max(v.abs()));
                    let gap = got.iter().zip(wanted).fold(0.0_f64, |m, (a, b)| m.max((f64::from(*a) - b).abs()));
                    assert!(got.len() == wanted.len() && gap <= 1e-4 * size, "tour {turn} : écart {gap} sur {size}");
                }
            }
        }
    }
}

#[test]
fn fichiers_abimes() {
    let mut rng = seed(2);
    let (mut refused, mut accepted) = (0, 0);
    for _ in 0..3000 {
        let (file, input, _) = random(&mut rng);
        let mut bad = file.clone();
        match rng.pick(0, 3) {
            0 => bad.truncate(rng.pick(0, file.len() - 1)),
            1 => bad.extend([0; 4]),
            _ => {
                // Surtout les premiers octets : ce sont des dimensions.
                for _ in 0..rng.pick(1, 3) {
                    let at = 4 * rng.pick(2, (file.len() / 4 - 1).min(30));
                    let value = [rng.pick(0, 40) as u32, rng.next() as u32, u32::MAX, 0][rng.pick(0, 3)];
                    bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
                }
            }
        }
        // Accepté ou refusé, mais jamais d'arrêt brutal ; une image de mauvaise taille est refusée aussi.
        match Model::load(&bad, 2) {
            Err(_) => refused += 1,
            Ok(mut model) => {
                accepted += 1;
                let right = model.input().iter().product::<usize>();
                assert_eq!(model.run(&input).is_ok(), right == input.len());
            }
        }
    }
    println!("{refused} refusés, {accepted} acceptés");
    assert!(refused > 1000);
}

#[test]
fn coeurs_surcharges() {
    let mut rng = seed(3);
    let (file, input, _) = loop {
        let case = random(&mut rng);
        if case.0.len() > 100_000 {
            break case;
        }
    };
    let wanted = Model::load(&file, 1).unwrap().run(&input).unwrap();
    // Bien plus de threads que de cœurs, pour multiplier les interruptions au mauvais moment.
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..20 {
                    let mut model = Model::load(&file, 8).unwrap();
                    for _ in 0..100 {
                        assert_eq!(model.run(&input).unwrap(), wanted);
                    }
                }
            });
        }
    });
}
