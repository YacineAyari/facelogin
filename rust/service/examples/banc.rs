//! Banc d'essai : rejoue des scénarios fabriqués, sans caméra ni droits. Il n'est jamais installé.
//! Entrée, une ligne par demande : {"peer", "req", "images": [...], "fin": "finie" | "masquee" | "panne"}.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, missing_docs)]

use std::io::{self, BufRead};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::{env, fs, vec};

use facelogind::engine::{End, Engine, Frame, Frames};
use facelogind::store::Store;
use facelogind::{refuse, Client, Refused, Res, Service};
use serde_json::{json, Value};

#[derive(Default)]
struct Script {
    images: vec::IntoIter<Value>,
    end: String,
    states: Vec<String>,
    gone: bool,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<Script>>, PathBuf);

impl Fake {
    /// Note l'état publié, à chaque image.
    fn note(&self) {
        let state: Value = fs::read(&self.1).map_or(Value::Null, |raw| serde_json::from_slice(&raw).unwrap());
        self.0.lock().unwrap().states.push(state["etat"].as_str().unwrap_or("").into());
    }
}

impl Engine for Fake {
    fn open(&self, _: u64, _: &dyn Fn() -> bool) -> Res<Box<dyn Frames>> {
        Ok(Box::new(self.clone()))
    }
}

impl Frames for Fake {
    fn next(&mut self, _: &dyn Fn() -> bool) -> Res<Result<Frame, End>> {
        self.note();
        let mut script = self.0.lock().unwrap();
        let next = script.images.next();
        if next.as_ref().is_some_and(|image| image.get("arret").is_some()) {
            script.gone = true;
            return Ok(Err(End::Over));
        }
        match (next, script.end.as_str()) {
            (Some(image), _) => Ok(Ok(Frame::parse(&image).expect("image invalide"))),
            (None, "masquee") => Ok(Err(End::Blocked)),
            (None, "panne") => refuse("panne simulée"),
            (None, _) => Ok(Err(End::Over)),
        }
    }
}

fn main() {
    let dir = PathBuf::from(env::args().nth(1).unwrap());
    let key = fs::read(dir.join("cle")).unwrap();
    let engine = Fake(Arc::default(), dir.join("etat"));
    let service = Service::new(Store::new(&dir, &key).unwrap(), engine.clone(), dir.clone());
    for line in io::stdin().lock().lines() {
        let mut scene: Value = serde_json::from_str(&line.unwrap()).unwrap();
        *engine.0.lock().unwrap() = Script {
            images: scene["images"].take().as_array().cloned().unwrap_or_default().into_iter(),
            end: scene["fin"].as_str().unwrap_or("finie").into(),
            ..Script::default()
        };
        let mut said = Vec::new();
        let gone = || engine.0.lock().unwrap().gone;
        let peer = scene["peer"].as_u64().unwrap() as u32;
        let answer = service.handle(&scene["req"], peer, &mut Client { say: &mut |v| said.push(v), gone: &gone });
        engine.note();
        let answer = answer.unwrap_or_else(|Refused(reason)| json!({"ok": false, "reason": reason}));
        let states = std::mem::take(&mut engine.0.lock().unwrap().states);
        eprintln!("{}", json!({"rep": answer, "dit": said, "etats": states}));
    }
}
