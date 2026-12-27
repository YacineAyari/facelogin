//! Mesure : `sonde MODELE ENTREE.f32 SORTIE COEURS [TOURS] [simple]`. Il n'est jamais installé.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, missing_docs)]
use std::{env, fs, time::Instant};

fn main() {
    let a: Vec<String> = env::args().collect();
    let (turns, plain) = (a.get(5).map_or(1, |n| n.parse().unwrap()), a.len() > 6);
    let t = Instant::now();
    let mut model = facelogin_modele::Model::load(&fs::read(&a[1]).unwrap(), a[4].parse().unwrap()).unwrap();
    let load = t.elapsed().as_secs_f64() * 1e3;
    if plain {
        model.plain();
    }
    let bytes = fs::read(&a[2]).unwrap();
    let values: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    let mut times = Vec::new();
    let mut out = Vec::new();
    for turn in 0..turns {
        for image in values.chunks_exact(model.input().iter().product()) {
            let t = Instant::now();
            let result = model.run(image).unwrap();
            times.push(t.elapsed().as_secs_f64() * 1e3);
            if turn == 0 {
                out.extend(result.into_iter().flatten().flat_map(f32::to_le_bytes));
            }
        }
    }
    fs::write(&a[3], out).unwrap();
    times.sort_by(f64::total_cmp);
    println!("{load:.0} {:.2} {:.2}", times[times.len() / 2], times[times.len() * 9 / 10]);
}
