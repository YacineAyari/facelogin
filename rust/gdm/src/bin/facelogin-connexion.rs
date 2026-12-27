//! Connexion par visage au démarrage. La désactiver efface aussi le mot de passe chiffré.
#![forbid(unsafe_code)]

use std::process::ExitCode;

use facelogin_gdm::{disable_autologin, enable, launch, service};

fn main() -> ExitCode {
    launch(|args| {
        let user = args.get(1).copied();
        match args.first().copied() {
            Some("activer") => {
                disable_autologin()?;
                if !service("connexion-activer", user)? {
                    return Ok(false);
                }
                enable()?;
                Ok(true)
            }
            Some("desactiver") => service("connexion-desactiver", user),
            _ => Err("usage : sudo facelogin-connexion {activer|desactiver} [utilisateur]".into()),
        }
    })
}
