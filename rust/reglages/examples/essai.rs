//! Essai de l'application avec un faux service : même déroulé que l'ancien essai en Python. Il n'est jamais installé.
//! Captures dans ESSAI_OUT ; `faux-ctl` à côté de `gui/essai/essai.py`, donné en premier argument.
#![allow(clippy::unwrap_used, missing_docs)]
use std::rc::Rc;
use std::sync::Mutex;
use std::time::Duration;
use std::{env, fs, thread};

use adw::prelude::*;
use facelogin_reglages::{Mood, Tools, Window};
use gtk::{gdk, glib};
use serde_json::json;

static ASKED: Mutex<Vec<&str>> = Mutex::new(Vec::new());

fn ck(name: &str, ok: bool) {
    println!("ESSAI {} {name}", if ok { "ok    " } else { "ECHEC " });
}

async fn wait(ms: u64) {
    glib::timeout_future(Duration::from_millis(ms)).await;
}

async fn end(w: &Window) {
    for _ in 0..60 {
        if !w.guide.running() {
            break;
        }
        wait(100).await;
    }
    wait(700).await;
}

fn file(name: &str) -> String {
    format!("{}/{name}", env::var("ESSAI_OUT").unwrap())
}

fn shot(w: &Window, paint: &gtk::WidgetPaintable, name: &str) {
    let snapshot = gtk::Snapshot::new();
    paint.snapshot(&snapshot, f64::from(w.window.width()), f64::from(w.window.height()));
    match snapshot.to_node() {
        Some(node) => {
            let texture: gdk::Texture = w.window.renderer().unwrap().render_texture(node, None);
            texture.save_to_png(file(&format!("{name}.png"))).unwrap();
        }
        None => println!("ESSAI info : capture vide {name}"),
    }
}

async fn run(w: Rc<Window>) {
    let paint = gtk::WidgetPaintable::new(Some(&w.window));
    let g = &w.guide;
    let fake = |text: &str| fs::write(file("faux"), text).unwrap();
    let runs = || fs::read_to_string(file("lancements")).unwrap();
    let asked = |c: &str| ASKED.lock().unwrap().contains(&c);
    let text = |l: &gtk::Label| l.text().to_string();
    let label = |b: &gtk::Button| b.label().unwrap().to_string();
    let page = || w.stack.visible_child_name().unwrap().to_string();
    fake("");
    wait(900).await;
    shot(&w, &paint, "reglages");
    ck("ligne Ameliorer visible", w.improve.is_visible());
    ck("verrouillage actif", w.lock.is_active());
    w.lock.set_active(false);
    wait(300).await;
    ck("desactiver ne vise que ce compte, sans mot de passe", asked("lock-off") && !w.busy());
    w.capture("enregistrer");
    wait(300).await;
    ck("vue guidee, reglages bloques", page() == "guide" && w.busy());
    wait(900).await;
    ck("etape 2", text(&g.step).contains("2 sur 5") && text(&g.title).contains("GAUCHE"));
    wait(300).await;
    shot(&w, &paint, "gauche");
    ck("le visage se tourne a gauche", g.shown().0 > 0.1);
    g.back.emit_clicked();
    wait(200).await;
    ck("annuler previent le service", asked("cancel"));
    end(&w).await;
    shot(&w, &paint, "question");
    ck("question lunettes, anneau rempli", text(&g.title).contains("lunettes") && g.shown().1 == 5 && w.busy());
    fake("trop différent de l'enregistrement : refaites l'enregistrement complet");
    g.next.emit_clicked();
    wait(400).await;
    shot(&w, &paint, "lunettes");
    ck("etape lunettes", text(&g.step).contains("Avec vos lunettes"));
    end(&w).await;
    shot(&w, &paint, "lunettes_echec");
    let hint = text(&g.hint);
    let clear = hint.contains("reste enregistré") && !hint.contains("refaites");
    ck("echec lunettes explique", clear && label(&g.next) == "Réessayer");
    fake("");
    g.next.emit_clicked();
    wait(300).await;
    end(&w).await;
    shot(&w, &paint, "lunettes_ok");
    ck("lunettes ajoutees", text(&g.title) == "Lunettes ajoutées");
    ck("un seul mot de passe pour tout", runs() == "x");
    g.next.emit_clicked();
    wait(500).await;
    let won = text(&w.title) == "C'est bien vous !" && w.mood() == Mood::Happy;
    ck("Tester lance l'essai", page() == "reglages" && won);
    ck("autorisation rendue", runs() == "x-" && !g.authorised());
    wait(3200).await;
    ck("reglages debloques", !w.busy());
    w.capture("enregistrer");
    wait(300).await;
    end(&w).await;
    g.back.emit_clicked();
    wait(100).await;
    ck("Non : ecran final", text(&g.title) == "Visage enregistré" && label(&g.next) == "Tester");
    g.back.emit_clicked();
    wait(400).await;
    ck("Terminer", !w.busy() && runs() == "x-x-");
    w.capture("ameliorer");
    wait(300).await;
    end(&w).await;
    ck("amelioration seule", text(&g.title) == "Reconnaissance améliorée");
    g.back.emit_clicked();
    wait(300).await;
    fake("pose non captée, rien n'a été modifié");
    w.capture("enregistrer");
    wait(300).await;
    end(&w).await;
    ck("echec explique", label(&g.next) == "Réessayer" && text(&g.hint).contains("rien n'a été modifié"));
    fake("interrompu, rien n'a été modifié");
    g.next.emit_clicked();
    wait(300).await;
    end(&w).await;
    ck("annulation : retour aux reglages", page() == "reglages" && !w.busy());
}

fn tools(ctl: &str, root: &[&str]) -> Tools {
    Tools {
        ctl: ctl.into(),
        root: root.iter().map(ToString::to_string).collect(),
        lock_enabled: || true,
        ask: |command| {
            ASKED.lock().unwrap().push(command);
            thread::sleep(Duration::from_millis(50));
            let names = ["ok", "enrolled", "login", "secret", "lock"];
            let mut answer = json!({ "fails": 0, "max": 5 });
            answer.as_object_mut().unwrap().extend(names.map(|n| (n.to_owned(), json!(true))));
            Some(answer)
        },
        ..Tools::default()
    }
}

fn main() {
    let ctl = env::args().nth(1).unwrap();
    let app = adw::Application::builder().application_id("local.facelogin.Essai").build();
    app.connect_activate(move |app| {
        if env::var("SOMBRE").is_ok_and(|v| !v.is_empty()) {
            adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        }
        let (app, ctl) = (app.clone(), ctl.clone());
        if ctl == "etat" {
            // Vrai service : utilisé par service/essai-comptes.sh.
            let window = Window::open(&app, Tools::default());
            window.window.present();
            glib::timeout_add_local_once(Duration::from_secs(2), move || {
                println!("GUI {} | {} | {}", window.title.text(), window.enroll.title(), window.lock.is_active());
                app.quit();
            });
            return;
        }
        let hold = app.hold();
        let window = Window::open(&app, tools(&ctl, &[]));
        window.window.present();
        glib::spawn_future_local(async move {
            run(Rc::clone(&window)).await;
            window.window.close();
            let refused = Window::open(&app, tools(&ctl, &["/bin/false"]));
            refused.window.present();
            wait(300).await;
            refused.capture("enregistrer");
            wait(500).await;
            ck("mot de passe refuse : retour aux reglages", !refused.busy() && !refused.guide.running());
            println!("ESSAI FIN");
            drop(hold);
            app.quit();
        });
    });
    app.run_with_args::<&str>(&[]);
}
