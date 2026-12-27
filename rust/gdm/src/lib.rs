//! Modifie la configuration de GDM : les lignes de Facelogin dans `/etc/pam.d/gdm-password` et la connexion automatique.
//!
//! Chaque fichier est remplacé en une seule opération : une coupure de courant laisse l'ancien ou le nouveau, jamais un
//! fichier incomplet. Au moindre doute sur sa structure, rien n'est modifié.
#![forbid(unsafe_code)]

use std::error::Error;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{self, Command, ExitCode};

/// Racine des fichiers, changée seulement à la compilation pour les essais.
const ROOT: Option<&str> = option_env!("FACELOGIN_ESSAI_RACINE");
const BEGIN: &str = "# >>> facelogin";
const END: &str = "# <<< facelogin";
const INCLUDE: &str = "@include common-auth";
/// Si le visage échoue, la 3e ligne saute les deux suivantes et rend la main au mot de passe.
const FACE: &str = "auth required pam_permit.so
auth [success=1 default=ignore] pam_facelogin.so visage
auth [default=2] pam_permit.so
auth optional pam_gnome_keyring.so
auth sufficient pam_permit.so";
const PASSWORD: &str =
    "auth optional pam_exec.so quiet expose_authtok /opt/facelogin/service/facelogin-pam mot-de-passe-ok";

/// Résultat d'une action.
pub type Res<T> = Result<T, Box<dyn Error>>;

fn at(path: &str) -> PathBuf {
    PathBuf::from(format!("{}{path}", ROOT.unwrap_or_default()))
}

fn pam() -> PathBuf {
    at("/etc/pam.d/gdm-password")
}

fn read(path: &Path) -> Res<String> {
    fs::read_to_string(path).map_err(|e| format!("{} : {e}", path.display()).into())
}

/// Remplace un fichier d'un seul coup.
fn replace(path: &Path, text: &str, mode: u32) -> Res<()> {
    let folder = path.parent().ok_or("chemin invalide")?;
    let new = folder.join(format!(".facelogin.{}", process::id()));
    let write = || -> io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
        file.write_all(text.as_bytes())?;
        file.set_permissions(Permissions::from_mode(mode))?;
        file.sync_all()?;
        fs::rename(&new, path)?;
        fs::File::open(folder)?.sync_all()
    };
    write().map_err(|e| {
        let _ = fs::remove_file(&new);
        format!("{} : {e}", path.display()).into()
    })
}

/// Garde une copie de l'original, la première fois seulement.
fn keep(path: &Path, name: &str) -> Res<()> {
    let copy = at("/etc/facelogin").join(name);
    if copy.exists() {
        return Ok(());
    }
    fs::create_dir_all(at("/etc/facelogin"))?;
    replace(&copy, &read(path)?, fs::metadata(path)?.permissions().mode() & 0o7777)
}

fn odd(path: &Path) -> Box<dyn Error> {
    format!("Structure de {} inattendue, rien modifié.", path.display()).into()
}

/// Le texte sans les lignes de Facelogin. `None` si un bloc n'est pas fermé : couper jusqu'à la fin du fichier
/// supprimerait des règles qui ne nous appartiennent pas.
fn without(text: &str) -> Option<String> {
    let (mut kept, mut inside) = (String::new(), false);
    for line in text.trim_end_matches('\n').split('\n') {
        match (inside, line) {
            (false, BEGIN) => inside = true,
            (false, END) => return None,
            (false, _) => kept += &format!("{line}\n"),
            (true, _) => inside = line != END,
        }
    }
    (!inside).then_some(kept)
}

/// Le texte avec les lignes de Facelogin autour de la première règle du mot de passe.
fn with(text: &str) -> Option<String> {
    let (mut out, mut found) = (String::new(), false);
    for line in without(text)?.lines() {
        let rule = line.strip_prefix(INCLUDE).is_some_and(|rest| rest.chars().all(|c| matches!(c, ' ' | '\t')));
        if rule && !found {
            found = true;
            out += &format!("{BEGIN}\n{FACE}\n{END}\n{line}\n{BEGIN}\n{PASSWORD}\n{END}\n");
        } else {
            out += &format!("{line}\n");
        }
    }
    found.then_some(out)
}

/// Configuration qui serait installée.
pub fn preview() -> Res<String> {
    with(&read(&pam())?).ok_or_else(|| odd(&pam()))
}

/// Active le visage dans GDM pour tout l'ordinateur.
pub fn enable() -> Res<()> {
    let text = preview()?;
    keep(&pam(), "gdm-password.orig")?;
    replace(&pam(), &text, 0o644)?;
    println!("Visage activé.");
    Ok(())
}

/// Retire Facelogin de GDM.
pub fn disable() -> Res<()> {
    let text = without(&read(&pam())?).ok_or_else(|| odd(&pam()))?;
    replace(&pam(), &text, 0o644)?;
    println!("Visage désactivé, mot de passe seul.");
    Ok(())
}

/// Active GDM s'il ne l'est pas encore.
pub fn enable_if_needed() -> Res<()> {
    if read(&pam())?.lines().any(|line| line == BEGIN) {
        return Ok(());
    }
    enable()
}

/// Fin de la ligne si elle active la connexion automatique.
fn autologin(line: &str) -> Option<&str> {
    let strip = |text: &'static str, line: &'_ str| {
        line.get(..text.len()).filter(|start| start.eq_ignore_ascii_case(text)).map(|_| text.len())
    };
    let line = line.trim_start();
    let value = line.get(strip("AutomaticLoginEnable", line)?..)?.trim_start().strip_prefix('=')?.trim_start();
    value.get(strip("true", value)?..)
}

/// Coupe la connexion automatique, qui ouvrirait la session sans visage ni mot de passe.
pub fn disable_autologin() -> Res<()> {
    let path = at("/etc/gdm3/custom.conf");
    let text = read(&path)?;
    if !text.lines().any(|line| autologin(line).is_some()) {
        return Ok(());
    }
    keep(&path, "custom.conf.orig")?;
    let new: String = text
        .split_inclusive('\n')
        .map(|line| autologin(line).map_or_else(|| line.into(), |rest| format!("AutomaticLoginEnable=false{rest}")))
        .collect();
    replace(&path, &new, fs::metadata(&path)?.permissions().mode() & 0o7777)?;
    println!("Connexion automatique désactivée.");
    Ok(())
}

/// Transmet une demande au service. Rend faux s'il refuse ; la commande a alors déjà affiché le motif.
pub fn service(action: &str, user: Option<&str>) -> Res<bool> {
    let program = at("/usr/local/bin/facelogin-ctl");
    let status = Command::new(&program).arg(action).args(user.filter(|u| !u.is_empty())).status();
    Ok(status.map_err(|e| format!("{} : {e}", program.display()))?.success())
}

/// Vérifie les droits, exécute, et affiche l'erreur éventuelle.
pub fn launch(action: impl FnOnce(&[&str]) -> Res<bool>) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = if ROOT.is_none() && facelogin_commun::own_uid() != 0 {
        Err("Lancez avec sudo.".into())
    } else {
        action(&args)
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unclosed_block_is_refused() {
        let text = format!("a\n{INCLUDE}\nb\n");
        let on = with(&text);
        assert_eq!(on.as_deref().and_then(without), Some(text));
        for cut in [BEGIN, END] {
            assert_eq!(without(&format!("a\n{cut}\nb\n")), None);
        }
        assert_eq!(on.as_deref().and_then(with), on);
    }
}
