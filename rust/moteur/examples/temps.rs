//! Mesure le temps de chaque étape sur la même image. Il n'est jamais installé.
#![allow(clippy::unwrap_used, missing_docs)]
use std::time::Instant;

use facelogin_moteur::{analyse::Analyst, image::Gray};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let image = Gray::new(400, 360, std::fs::read(args.get(2).unwrap()).unwrap()).unwrap();
    let threads = args.get(3).unwrap().parse().unwrap();
    let mut analyst = Analyst::load(args.get(1).unwrap().as_ref(), threads).unwrap();
    let time = |name: &str, work: &mut dyn FnMut()| {
        let mut all: Vec<f64> = (0..60)
            .map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(if args.len() > 4 { 60 } else { 0 }));
                let t = Instant::now();
                work();
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        all.sort_by(f64::total_cmp);
        println!("{name:12} {:.2} ms", all.get(30).unwrap());
    };
    time("contraste", &mut || drop(image.contrasted()));
    time("detail", &mut || assert!(image.detail() > 0.0));
    time("redressement", &mut || drop(image.warped(&[1.1, 0.1, -40.0, -0.1, 1.1, -20.0], 256, 256)));
    time("total", &mut || assert!(analyst.analyse(&image).unwrap().face.is_some()));
}
