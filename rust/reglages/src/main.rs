//! Lancement de l'application de réglages.
#![forbid(unsafe_code)]

use adw::prelude::*;
use facelogin_reglages::{Tools, Window};
use gtk::glib::ExitCode;

fn main() -> ExitCode {
    let app = adw::Application::builder().application_id("local.facelogin.Config").build();
    app.connect_activate(|app| match app.active_window() {
        Some(window) => window.present(),
        None => Window::open(app, Tools::default()).window.present(),
    });
    app.run()
}
