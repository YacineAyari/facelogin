//! Enregistrement ou amélioration, guidé par l'animation.
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;

use crate::capital;
use crate::draw::GuidedFace;
use crate::window::Window;

type Action = Rc<dyn Fn(&Rc<Guide>)>;

/// Vue qui remplace les réglages pendant une capture.
pub struct Guide {
    /// La vue entière.
    pub view: gtk::Box,
    /// Phrase principale.
    pub title: gtk::Label,
    /// Précision sous la phrase principale.
    pub hint: gtk::Label,
    /// Numéro de l'étape.
    pub step: gtk::Label,
    /// Bouton de gauche.
    pub back: gtk::Button,
    /// Bouton principal.
    pub next: gtk::Button,
    window: RefCell<Weak<Window>>,
    face: GuidedFace,
    on_back: RefCell<Action>,
    on_next: RefCell<Action>,
    running: Cell<bool>,
    action: Cell<&'static str>,
    glasses: Cell<bool>,
    /// Entrée du programme déjà autorisé, tant qu'il attend une autre capture.
    pipe: RefCell<Option<gio::OutputStream>>,
}

fn label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).css_classes(classes.to_vec()).build()
}

impl Guide {
    pub(crate) fn new() -> Rc<Self> {
        let view = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(14)
            .valign(gtk::Align::Center)
            .margin_start(24)
            .margin_end(24)
            .margin_top(12)
            .margin_bottom(24)
            .build();
        let (title, hint, step) = (label(&["title-1"]), label(&["dim-label"]), label(&["caption", "dim-label"]));
        title.set_height_request(76);
        hint.set_height_request(44);
        hint.set_valign(gtk::Align::Start);
        let back = gtk::Button::builder().label("Annuler").css_classes(["pill"]).build();
        let next = gtk::Button::builder().css_classes(["pill", "suggested-action"]).build();
        let row = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
        row.append(&back);
        row.append(&next);
        let face = GuidedFace::new(320);
        view.append(&face.area);
        view.append(&step);
        view.append(&title);
        view.append(&hint);
        view.append(&row);
        let nothing: Action = Rc::new(|_| {});
        let guide = Rc::new(Self {
            view,
            title,
            hint,
            step,
            back,
            next,
            window: RefCell::default(),
            face,
            on_back: RefCell::new(Rc::clone(&nothing)),
            on_next: RefCell::new(nothing),
            running: Cell::new(false),
            action: Cell::new(""),
            glasses: Cell::new(false),
            pipe: RefCell::new(None),
        });
        let me = Rc::downgrade(&guide);
        guide.back.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                let action = Rc::clone(&me.on_back.borrow());
                action(&me);
            }
        });
        let me = Rc::downgrade(&guide);
        guide.next.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                let action = Rc::clone(&me.on_next.borrow());
                action(&me);
            }
        });
        guide
    }

    pub(crate) fn attach(&self, window: &Rc<Window>) {
        *self.window.borrow_mut() = Rc::downgrade(window);
    }

    fn window(&self) -> Option<Rc<Window>> {
        self.window.borrow().upgrade()
    }

    /// Capture en cours.
    pub fn running(&self) -> bool {
        self.running.get()
    }

    /// Programme autorisé encore ouvert.
    pub fn authorised(&self) -> bool {
        self.pipe.borrow().is_some()
    }

    /// Rotation affichée, et nombre de poses presque remplies.
    pub fn shown(&self) -> (f64, usize) {
        self.face.shown()
    }

    fn buttons(&self, back: Option<(&str, Action)>, next: Option<(&str, Action)>) {
        for (button, slot, wanted) in [(&self.back, &self.on_back, back), (&self.next, &self.on_next, next)] {
            button.set_visible(wanted.is_some());
            button.set_sensitive(true);
            let (text, action) = wanted.unwrap_or_else(|| ("", Rc::new(|_| {})));
            button.set_label(text);
            *slot.borrow_mut() = action;
        }
    }

    /// Lance une capture : « enregistrer » ou « ameliorer ».
    pub(crate) fn start(self: &Rc<Self>, action: &'static str, glasses: bool) {
        self.action.set(action);
        self.glasses.set(glasses);
        self.running.set(true);
        self.face.reset();
        self.step.set_text(" ");
        self.buttons(None, None);
        let pipe = self.pipe.take();
        if let Some(pipe) = pipe {
            // Déjà autorisé : même programme, pas de nouveau mot de passe.
            if pipe.write_all(format!("{action}\n").as_bytes(), gio::Cancellable::NONE).is_ok() {
                *self.pipe.borrow_mut() = Some(pipe);
                self.title.set_text("Regardez l'écran");
                self.hint.set_text("");
                return;
            }
        }
        self.title.set_text("Mot de passe administrateur");
        self.hint.set_text("Confirmez dans la fenêtre qui s'ouvre, puis regardez l'écran.");
        let Some(window) = self.window() else { return };
        let mut command: Vec<&OsStr> = window.tools.root.iter().map(OsStr::new).collect();
        command.extend([window.tools.ctl.as_str(), action, "--direct"].map(OsStr::new));
        let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDIN_PIPE;
        let process = match gio::Subprocess::newv(&command, flags) {
            Ok(process) => process,
            Err(e) => return self.finish(false, e.message()),
        };
        let (Some(input), Some(output)) = (process.stdin_pipe(), process.stdout_pipe()) else { return };
        *self.pipe.borrow_mut() = Some(input.clone());
        let me = Rc::clone(self);
        glib::spawn_future_local(async move {
            let lines = gio::DataInputStream::new(&output);
            let current = |me: &Self| me.pipe.borrow().as_ref() == Some(&input);
            while let Ok(Some(line)) = lines.read_line_utf8_future(glib::Priority::DEFAULT).await {
                if let (true, Ok(message)) = (current(&me), serde_json::from_str::<Value>(&line)) {
                    me.message(&message);
                }
            }
            if current(&me) {
                me.pipe.take();
                if me.running() {
                    me.finish(false, "");
                }
            }
        });
    }

    /// Rend l'autorisation administrateur et revient aux réglages.
    fn close(&self, test: bool) {
        if let Some(pipe) = self.pipe.take() {
            let _ = pipe.close(gio::Cancellable::NONE);
        }
        if let Some(window) = self.window() {
            window.end_capture(test);
        }
    }

    fn message(self: &Rc<Self>, message: &Value) {
        if let Some(result) = message.get("result") {
            let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
            return self.finish(ok, result.get("reason").and_then(Value::as_str).unwrap_or_default());
        }
        if !self.back.is_visible() {
            self.buttons(Some(("Annuler", Rc::new(|me: &Rc<Self>| me.cancel()))), None);
        }
        if let Some(live) = message.get("live") {
            self.face.feed(live);
            let number = |key: &str| live.get(key).and_then(Value::as_u64).unwrap_or(0);
            let text = |key: &str| live.get(key).and_then(Value::as_str).unwrap_or_default();
            let step = if self.glasses.get() { "Avec vos lunettes : étape" } else { "Étape" };
            self.step.set_text(&format!("{step} {} sur {}", number("n") + 1, number("total")));
            self.hint.set_text(&match (text("hint"), number("got"), text("pose")) {
                ("", 0, _) => String::new(),
                ("", _, "bouge") => "Parfait, continuez".into(),
                ("", ..) => "Parfait, ne bougez plus".into(),
                (hint, ..) => capital(hint),
            });
        } else if let Some(info) = message.get("info").and_then(Value::as_str).filter(|i| !i.starts_with("  ")) {
            self.title.set_text(info);
        }
    }

    pub(crate) fn cancel(&self) {
        self.back.set_sensitive(false);
        if let Some(window) = self.window() {
            let ask = window.tools.ask;
            drop(gio::spawn_blocking(move || ask("cancel")));
        }
    }

    fn finish(self: &Rc<Self>, ok: bool, reason: &str) {
        self.running.set(false);
        let Some(window) = self.window() else { return };
        let (glasses, close): (bool, Action) = (self.glasses.get(), Rc::new(|me| me.close(false)));
        if !ok && (reason.is_empty() || reason.starts_with("interrompu")) {
            window.toast(if glasses {
                "Visage enregistré, lunettes non ajoutées"
            } else {
                "Annulé, rien n'a été modifié"
            });
            return self.close(false);
        }
        self.face.finish(ok);
        self.step.set_text(" ");
        if ok && self.action.get() == "enregistrer" {
            window.first_enrolled();
            return self.ask_glasses();
        }
        if ok {
            return self.done(if glasses { "Lunettes ajoutées" } else { "Reconnaissance améliorée" });
        }
        self.title.set_text(if glasses { "Lunettes non ajoutées" } else { "Pas tout à fait" });
        let mut reason = reason.to_owned();
        if glasses {
            let short = reason.replace(", rien n'a été modifié", "");
            let short = short.split(" : refaites").next().unwrap_or_default();
            reason = format!("{short}. Votre visage sans lunettes reste enregistré.");
        }
        self.hint.set_text(&capital(&reason));
        let again: Action = Rc::new(|me| me.start(me.action.get(), me.glasses.get()));
        self.buttons(Some((if glasses { "Terminer" } else { "Fermer" }, close)), Some(("Réessayer", again)));
    }

    fn ask_glasses(&self) {
        self.step.set_text("Visage enregistré");
        self.title.set_text("Portez-vous des lunettes ?");
        self.hint.set_text(
            "Si oui, mettez-les maintenant : quelques captures suffisent pour vous reconnaître avec et sans.",
        );
        let no: Action = Rc::new(|me| me.done("Visage enregistré"));
        self.buttons(Some(("Non", no)), Some(("Oui, je les ai mises", Rc::new(|me| me.start("ameliorer", true)))));
    }

    fn done(&self, title: &str) {
        self.step.set_text(" ");
        self.title.set_text(title);
        self.hint.set_text("Vous pouvez faire un essai tout de suite.");
        self.buttons(Some(("Terminer", Rc::new(|me| me.close(false)))), Some(("Tester", Rc::new(|me| me.close(true)))));
    }
}
