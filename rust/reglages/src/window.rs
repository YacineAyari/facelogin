//! La fenêtre des réglages.
use std::cell::Cell;
use std::ffi::OsStr;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;

use crate::draw::{Face, Mood};
use crate::{accepted, capital, flag, Guide, Tools};

const EXTENSION: &str = "facelogin@local";

type Action = fn(&Rc<Window>);

/// La fenêtre et ses éléments.
pub struct Window {
    /// Fenêtre GTK.
    pub window: adw::ApplicationWindow,
    /// Vue de capture.
    pub guide: Rc<Guide>,
    /// Réglages ou capture.
    pub stack: gtk::Stack,
    /// État en gros caractères.
    pub title: gtk::Label,
    /// Interrupteur de l'écran de verrouillage.
    pub lock: adw::SwitchRow,
    /// Ligne « Améliorer la reconnaissance ».
    pub improve: adw::ActionRow,
    /// Ligne « Enregistrer mon visage ».
    pub enroll: adw::ActionRow,
    /// Bouton d'essai.
    pub test: gtk::Button,
    pub(crate) tools: Tools,
    toasts: adw::ToastOverlay,
    face: Face,
    text: gtk::Label,
    anim: adw::SwitchRow,
    boot: adw::SwitchRow,
    reset: adw::ActionRow,
    delete: adw::ActionRow,
    /// Action en cours : l'état n'est plus rafraîchi.
    busy: Cell<bool>,
    /// Mise à jour des interrupteurs par le programme, et non par la personne.
    loading: Cell<bool>,
    enrolled: Cell<bool>,
}

/// Connexion automatique de GDM : la session s'ouvre alors sans rien demander.
fn autologin() -> bool {
    let file = glib::KeyFile::new();
    file.load_from_file("/etc/gdm3/custom.conf", glib::KeyFileFlags::NONE).is_ok()
        && file.string("daemon", "AutomaticLoginEnable").is_ok_and(|v| v.eq_ignore_ascii_case("true"))
}

fn switch(title: &str, subtitle: &str) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).build()
}

fn button(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(subtitle).activatable(true).build();
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row
}

fn label(class: &str) -> gtk::Label {
    gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).css_classes([class]).build()
}

/// Active ou coupe l'animation de l'écran de verrouillage.
fn set_animation(on: bool) {
    let shell = gio::Settings::new("org.gnome.shell");
    let others = |key: &str| -> Vec<String> {
        shell.strv(key).iter().map(ToString::to_string).filter(|x| x != EXTENSION).collect()
    };
    let mut enabled = others("enabled-extensions");
    if on {
        enabled.push(EXTENSION.into());
        let _ = shell.set_strv("disabled-extensions", others("disabled-extensions"));
    }
    let _ = shell.set_strv("enabled-extensions", enabled);
}

fn animation() -> bool {
    let shell = gio::Settings::new("org.gnome.shell");
    let has = |key: &str| shell.strv(key).iter().any(|x| x == EXTENSION);
    has("enabled-extensions") && !has("disabled-extensions")
}

impl Window {
    /// Construit la fenêtre, sans l'afficher.
    pub fn open(app: &adw::Application, tools: Tools) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Facelogin")
            .default_width(560)
            .default_height(760)
            .build();
        let page = adw::PreferencesPage::new();
        let guide = Guide::new();
        let stack =
            gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(250).build();
        stack.add_named(&page, Some("reglages"));
        stack.add_named(&guide.view, Some("guide"));
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&stack));
        let view = adw::ToolbarView::new();
        view.set_content(Some(&toasts));
        view.add_top_bar(&adw::HeaderBar::new());
        window.set_content(Some(&view));

        let top = adw::PreferencesGroup::new();
        let state = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let (face, title, text) = (Face::new(140), label("title-2"), label("dim-label"));
        let test = gtk::Button::builder()
            .label("Tester maintenant")
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        state.append(&face.area);
        state.append(&title);
        state.append(&text);
        state.append(&test);
        top.add(&state);
        page.add(&top);

        let user = glib::user_name().to_string_lossy().into_owned();
        let mine = format!("Réglages du compte {}, sans effet sur les autres comptes", glib::markup_escape_text(&user));
        let group = adw::PreferencesGroup::builder().title("Utilisation").description(mine).build();
        let lock = switch("Écran de verrouillage", "Déverrouiller votre session avec le visage");
        let anim = switch("Animation", "Afficher le visage animé pendant la reconnaissance");
        let boot = switch("Démarrage et trousseau", "");
        [&lock, &anim, &boot].into_iter().for_each(|row| group.add(row));
        page.add(&group);

        let group = adw::PreferencesGroup::builder().title("Mon visage").build();
        let enroll = button("", "Cinq poses guidées par une animation, environ 20 secondes");
        let improve =
            button("Améliorer la reconnaissance", "Lunettes, autre éclairage ou autre position : environ 10 secondes");
        let reset = button("Remettre les essais à zéro", "");
        let delete = button("Supprimer mes données faciales", "Le mot de passe restera votre seul moyen de connexion");
        delete.add_css_class("error");
        [&enroll, &improve, &reset, &delete].into_iter().for_each(|row| group.add(row));
        page.add(&group);

        let safety =
            "Vos deux yeux doivent être ouverts et tournés vers l'écran. Aucune image n'est conservée : seules \
            des données chiffrées restent sur cet ordinateur.\n\nUne photo imprimée a été refusée pendant nos essais, \
            mais aucune imitation plus soignée n'a été essayée. Dans un lieu peu sûr, préférez le mot de passe.";
        page.add(&adw::PreferencesGroup::builder().title("Sécurité").description(safety).build());

        let me = Rc::new(Self {
            window,
            guide,
            stack,
            title,
            lock,
            improve,
            enroll,
            test,
            tools,
            toasts,
            face,
            text,
            anim,
            boot,
            reset,
            delete,
            busy: Cell::new(false),
            loading: Cell::new(false),
            enrolled: Cell::new(false),
        });
        me.guide.attach(&me);
        me.connect();
        me.refresh();
        let again = Rc::downgrade(&me);
        glib::timeout_add_seconds_local(3, move || match again.upgrade() {
            Some(me) => {
                me.refresh();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        me
    }

    fn connect(self: &Rc<Self>) {
        // La fenêtre garde ses éléments en vie jusqu'à sa fermeture.
        let me = Rc::clone(self);
        self.window.connect_close_request(move |_| {
            if me.guide.running() {
                (me.tools.ask)("cancel");
            }
            glib::Propagation::Proceed
        });
        let link = |action: fn(&Rc<Self>)| {
            let me = Rc::downgrade(self);
            move || {
                if let Some(me) = me.upgrade() {
                    action(&me);
                }
            }
        };
        let action = link(Self::run_test);
        self.test.connect_clicked(move |_| action());
        let action = link(Self::on_lock);
        self.lock.connect_active_notify(move |_| action());
        let action = link(Self::on_boot);
        self.boot.connect_active_notify(move |_| action());
        let action = link(|me| {
            if !me.loading.get() {
                set_animation(me.anim.is_active());
            }
        });
        self.anim.connect_active_notify(move |_| action());
        let rows: [(&adw::ActionRow, Action); 4] = [
            (&self.enroll, Self::confirm_enroll),
            (&self.improve, Self::confirm_improve),
            (&self.reset, |me| me.root(&[&me.tools.ctl, "deverrouiller"], "Compteur remis à zéro")),
            (&self.delete, Self::confirm_delete),
        ];
        for (row, action) in rows {
            let action = link(action);
            let busy = Rc::downgrade(self);
            row.connect_activated(move |_| {
                if busy.upgrade().is_some_and(|me| !me.busy.get()) {
                    action();
                }
            });
        }
    }

    /// Action en cours.
    pub fn busy(&self) -> bool {
        self.busy.get()
    }

    /// Expression du visage affiché dans les réglages.
    pub fn mood(&self) -> Mood {
        self.face.mood()
    }

    pub(crate) fn toast(&self, text: &str) {
        let toast = adw::Toast::builder().title(glib::markup_escape_text(text)).timeout(4).build();
        self.toasts.add_toast(toast);
    }

    /// Pose une question au service sans bloquer la fenêtre, puis traite la réponse.
    fn ask(self: &Rc<Self>, command: &'static str, then: impl FnOnce(&Rc<Self>, Option<Value>) + 'static) {
        let (me, ask) = (Rc::clone(self), self.tools.ask);
        glib::spawn_future_local(async move {
            let answer = gio::spawn_blocking(move || ask(command)).await.ok().flatten();
            then(&me, answer);
        });
    }

    /// Relit l'état du service et des réglages.
    pub fn refresh(self: &Rc<Self>) {
        if !self.busy.get() {
            self.ask("status", |me, answer| {
                if !me.busy.get() {
                    me.loading.set(true);
                    me.show(answer.as_ref());
                    me.loading.set(false);
                }
            });
        }
    }

    fn show(&self, answer: Option<&Value>) {
        let (on, enrolled) = (accepted(answer), flag(answer, "enrolled"));
        let number = |key: &str| answer.filter(|_| on).and_then(|a| a.get(key)).and_then(Value::as_u64);
        let (fails, limit) = (number("fails").unwrap_or(0), number("max").unwrap_or(5));
        let (title, text) = if !on {
            ("Service arrêté", "La reconnaissance faciale est indisponible. Votre mot de passe fonctionne normalement.")
        } else if !enrolled {
            ("Aucun visage enregistré", "Enregistrez votre visage pour commencer.")
        } else if fails >= limit {
            ("Bloqué après trop d'échecs", "Déverrouillez avec votre mot de passe ou remettez les essais à zéro.")
        } else {
            ("Prêt", "Regardez l'écran avec les deux yeux pour vous identifier.")
        };
        self.title.set_text(title);
        self.text.set_text(text);
        self.test.set_sensitive(enrolled && fails < limit);
        self.lock.set_sensitive(enrolled && Path::new(&self.tools.lock).exists());
        // Un service qui ne précise pas ce réglage n'a pas désactivé le compte.
        let allowed = answer.and_then(|a| a.get("lock")).and_then(Value::as_bool).unwrap_or(true);
        self.lock.set_active(enrolled && allowed && (self.tools.lock_enabled)());
        self.enrolled.set(enrolled);
        self.anim.set_active(animation());
        self.enroll.set_title(if enrolled { "Refaire l'enregistrement" } else { "Enregistrer mon visage" });
        self.enroll.set_sensitive(on);
        self.improve.set_visible(enrolled);
        self.reset.set_subtitle(&format!("{fails} échec(s) sur {limit}"));
        self.reset.set_sensitive(fails > 0);
        self.delete.set_sensitive(enrolled);
        let login = flag(answer, "login");
        self.boot.set_sensitive((enrolled || login) && Path::new(&self.tools.boot).exists());
        self.boot.set_active(login);
        self.boot.set_subtitle(if autologin() {
            "⚠ Connexion automatique activée : la session s'ouvre sans visage ni mot de passe"
        } else if !login {
            "Mot de passe demandé"
        } else if flag(answer, "secret") {
            "Ouvrir la session et le trousseau avec le visage"
        } else {
            "Presque prêt : déverrouillez une fois avec votre mot de passe pour le mémoriser"
        });
    }

    fn run_test(self: &Rc<Self>) {
        if self.busy.replace(true) {
            return;
        }
        self.test.set_sensitive(false);
        self.face.set(Mood::Search);
        self.title.set_text("Regardez l'écran…");
        self.text.set_text("");
        let start = Instant::now();
        self.ask("verify", move |me, answer| {
            let ok = accepted(answer.as_ref());
            let reason = match &answer {
                Some(answer) => answer.get("reason").and_then(Value::as_str).unwrap_or_default(),
                None => "service injoignable",
            };
            me.face.set(if ok {
                Mood::Happy
            } else if reason.contains("deux yeux") {
                Mood::Look
            } else {
                Mood::Sad
            });
            me.title.set_text(if ok { "C'est bien vous !" } else { "Non reconnu" });
            let time = format!("Reconnu en {:.1} s", start.elapsed().as_secs_f64()).replace('.', ",");
            me.text.set_text(&if ok { time } else { capital(reason) });
            let me = Rc::clone(me);
            glib::timeout_add_local_once(Duration::from_secs(3), move || me.release());
        });
    }

    fn release(self: &Rc<Self>) {
        self.busy.set(false);
        self.face.set(Mood::Idle);
        self.refresh();
    }

    /// Lance une commande avec les droits administrateur, puis annonce le résultat.
    fn root(self: &Rc<Self>, command: &[&str], message: &'static str) {
        self.busy.set(true);
        let words: Vec<&OsStr> =
            self.tools.root.iter().map(String::as_str).chain(command.iter().copied()).map(OsStr::new).collect();
        let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE;
        let process = gio::Subprocess::newv(&words, flags);
        let me = Rc::clone(self);
        glib::spawn_future_local(async move {
            let text = match process {
                Err(e) => e.message().to_owned(),
                Ok(process) => {
                    let (out, err) = process.communicate_utf8_future(None).await.unwrap_or_default();
                    let said = [out, err].into_iter().flatten().find(|t| !t.is_empty());
                    match if process.has_exited() { process.exit_status() } else { 1 } {
                        0 => message.into(),
                        126 | 127 => "Annulé".into(),
                        _ => said.map_or("Échec".into(), |t| t.trim().chars().take(120).collect()),
                    }
                }
            };
            me.toast(&text);
            me.release();
        });
    }

    fn on_lock(self: &Rc<Self>) {
        if self.loading.get() || self.busy.get() {
            return;
        }
        if self.lock.is_active() {
            return self.root(&[&self.tools.lock, "compte-activer"], "Visage activé pour votre compte");
        }
        self.busy.set(true);
        self.ask("lock-off", |me, answer| {
            let ok = accepted(answer.as_ref());
            me.toast(if ok { "Visage désactivé pour votre compte" } else { "Échec : service injoignable" });
            me.release();
        });
    }

    fn on_boot(self: &Rc<Self>) {
        if self.loading.get() || self.busy.get() {
            return;
        }
        if !self.boot.is_active() {
            return self.root(&[&self.tools.boot, "desactiver"], "Mot de passe mémorisé effacé");
        }
        self.busy.set(true);
        self.confirm(
            "Ouvrir la session avec le visage ?",
            "Votre mot de passe sera mémorisé, chiffré avec la puce TPM, pour ouvrir aussi le trousseau. Si le disque \
             n'est pas chiffré, une personne ayant l'ordinateur en main pourrait peut-être le récupérer.",
            "Activer",
            false,
            |me, yes| match yes {
                true => me.root(&[&me.tools.boot, "activer"], "Déverrouillez une fois avec votre mot de passe"),
                false => me.release(),
            },
        );
    }

    /// Capture réussie : au premier enregistrement de ce compte, l'animation est activée.
    pub(crate) fn first_enrolled(&self) {
        if !self.enrolled.replace(true) {
            set_animation(true);
        }
    }

    fn confirm(
        self: &Rc<Self>,
        title: &str,
        body: &str,
        yes: &str,
        danger: bool,
        then: impl Fn(&Rc<Self>, bool) + 'static,
    ) {
        let dialog = adw::AlertDialog::new(Some(title), Some(body));
        dialog.add_response("non", "Annuler");
        dialog.add_response("oui", yes);
        let look = if danger { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested };
        dialog.set_response_appearance("oui", look);
        let me = Rc::clone(self);
        dialog.connect_response(None, move |_, answer| then(&me, answer == "oui"));
        dialog.present(&self.window);
    }

    fn confirm_delete(self: &Rc<Self>) {
        self.confirm(
            "Supprimer vos données faciales ?",
            "Vous devrez refaire l'enregistrement pour utiliser à nouveau votre visage.",
            "Supprimer",
            true,
            |me, yes| {
                if yes {
                    me.root(&[&me.tools.ctl, "supprimer"], "Données faciales supprimées");
                }
            },
        );
    }

    fn confirm_enroll(self: &Rc<Self>) {
        self.confirm(
            "Enregistrer votre visage",
            "Placez-vous à 40-60 cm de l'écran et suivez l'animation. Si vous portez des lunettes, retirez-les : elles \
             seront ajoutées juste après. L'enregistrement actuel n'est remplacé qu'à la fin, si tout s'est bien passé.",
            "Commencer",
            false,
            |me, yes| {
                if yes {
                    me.capture("enregistrer");
                }
            },
        );
    }

    fn confirm_improve(self: &Rc<Self>) {
        self.confirm(
            "Améliorer la reconnaissance",
            "Installez-vous comme lorsque la reconnaissance a du mal : avec vos lunettes, dans cet éclairage ou à cette \
             place. Les nouvelles captures s'ajoutent à votre enregistrement.",
            "Commencer",
            false,
            |me, yes| {
                if yes {
                    me.capture("ameliorer");
                }
            },
        );
    }

    /// Passe à la vue de capture : « enregistrer » ou « ameliorer ».
    pub fn capture(&self, action: &'static str) {
        self.busy.set(true);
        self.guide.start(action, false);
        self.stack.set_visible_child(&self.guide.view);
    }

    pub(crate) fn end_capture(self: &Rc<Self>, test: bool) {
        self.stack.set_visible_child_name("reglages");
        self.release();
        if test {
            self.run_test();
        }
    }
}
