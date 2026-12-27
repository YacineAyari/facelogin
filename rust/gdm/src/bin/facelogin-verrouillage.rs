//! Active ou désactive le visage dans GDM pour tout l'ordinateur, ou pour un seul compte.
#![forbid(unsafe_code)]

use std::process::ExitCode;

use facelogin_gdm::{disable, enable, enable_if_needed, launch, preview, service};

fn main() -> ExitCode {
    launch(|args| {
        match args.first().copied() {
            Some("activer") => enable()?,
            Some("desactiver") => disable()?,
            Some("apercu") => print!("{}", preview()?),
            // Met en place GDM si besoin, puis active ce compte ; les autres gardent leur réglage.
            Some("compte-activer") => {
                enable_if_needed()?;
                return service("verrouillage-activer", args.get(1).copied());
            }
            _ => {
                return Err("usage : sudo facelogin-verrouillage {activer|desactiver|apercu} (tout le PC) ou \
                    compte-activer [utilisateur]"
                    .into())
            }
        }
        Ok(true)
    })
}
