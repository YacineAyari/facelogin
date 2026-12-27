//! Banc d'essai : applique le moteur aux images reçues sur l'entrée standard. Il n'est jamais installé.
//! Chaque demande : une lettre, largeur et hauteur (u32), les points, puis les paramètres propres à la demande.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, missing_docs)]
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Instant;

use facelogin_moteur::{analyse::Analyst, image::Gray, light::Light};
use serde_json::json;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut analyst = Analyst::load(Path::new(&args[1]), args[2].parse().unwrap()).unwrap();
    let (mut input, mut out) = (io::stdin().lock(), io::stdout().lock());
    let mut light = Light::default();
    let mut read = |n: usize| {
        let mut data = vec![0; n];
        input.read_exact(&mut data).ok().map(|()| data)
    };
    while let Some(head) = read(9) {
        let side = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap()) as usize;
        let (w, h) = (side(1), side(5));
        let image = Gray::new(w, h, read(w * h).unwrap()).unwrap();
        match head[0] {
            b'A' => {
                let t = Instant::now();
                let seen = analyst.analyse(&image).unwrap();
                let ms = t.elapsed().as_secs_f64() * 1e3;
                writeln!(out, "{}", json!({ "vu": seen.message(), "ms": ms })).unwrap();
            }
            b'C' => out.write_all(image.contrasted().pixels()).unwrap(),
            b'D' => writeln!(out, "{}", image.detail()).unwrap(),
            b'W' => {
                let m = read(48).unwrap();
                let m: Vec<f64> = m.chunks_exact(8).map(|b| f64::from_le_bytes(b.try_into().unwrap())).collect();
                out.write_all(image.warped(&m.try_into().unwrap(), 128, 128).unwrap().pixels()).unwrap();
            }
            b'L' => {
                // Paramètre : 0 clapet ouvert, 1 fermé, 2 ouvert et nouvelle séance.
                let state = read(1).unwrap()[0];
                if state == 2 {
                    light = Light::default();
                }
                light.shutter(state == 1);
                let kept = if light.blocked() { None } else { light.next(image) };
                let sum = kept.map(|i| i.pixels().iter().fold(7_u32, |s, &p| s.wrapping_mul(31) ^ u32::from(p)));
                writeln!(out, "{}", json!([light.blocked(), sum])).unwrap();
            }
            _ => return,
        }
        out.flush().unwrap();
    }
}
