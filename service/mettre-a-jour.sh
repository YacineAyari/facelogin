#!/bin/bash
# "comptes" en argument ajoute l'essai a plusieurs comptes (compte temporaire facelogin-essai).
# Installe la version de ce dossier (mot de passe demande) et previent quand il faut regarder l'ecran.
H=$(dirname "$(readlink -f "$0")")
notifier() { notify-send -a Facelogin -i local.facelogin.Config -h string:desktop-entry:local.facelogin.Config "$@"; }
if [ "${1:-}" = essai-notification ]; then notifier "Regardez l'écran" "Ceci est un essai de notification."; exit; fi
# Compile ici, sans droits administrateur, sauf dans une archive deja prete
R=$(dirname "$H"); [ -d "$R/binaires" ] || "$R/preparer.sh" compiler || { echo "compilation impossible, rien n'est modifie"; exit 1; }
(for i in $(seq 400); do grep -qs test-verrou /etc/pam.d/facelogin-test && { notifier -t 15000 "Regardez l'écran" "Vérification de votre visage en cours."; break; }; sleep 0.3; done) & N=$!
pkexec /bin/bash "$H/maj.sh" "$@"; C=$?
kill $N 2>/dev/null
if [ $C = 0 ]; then  # l'application est maintenant installee pour tous : retirer l'ancien raccourci personnel
  rm -f ~/.local/share/applications/local.facelogin.Config.desktop ~/.local/share/icons/hicolor/scalable/apps/local.facelogin.Config.svg
fi
exit $C
