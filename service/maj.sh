#!/bin/bash
# Met a jour les fichiers du projet, essaie la reconnaissance et revient a la version precedente en cas d'echec.
# Ne modifie pas la configuration de GDM. Appele par mettre-a-jour.sh.
set -euo pipefail
S=$(dirname "$(readlink -f "$0")"); R=$(dirname "$S"); source "$S/commun.sh"
B=/opt/facelogin.precedent; T=/etc/pam.d/facelogin-test; U=$(id -nu "${PKEXEC_UID:-${SUDO_UID:?a lancer avec pkexec ou sudo}}")
[ "$(id -u)" = 0 ] && [ -f $D/service/facelogin-pam ]
[ ! -e $B ] || [ -f $B/service/facelogin-pam ]
complet
rm -rf $B; cp -a $D $B; mkdir $B/autres; for f in "${DEHORS[@]}"; do [ ! -e "$f" ] || cp -p --parents "$f" $B/autres/; done
back() { trap - EXIT; set +e; echo "ECHEC (code $1) : retour a la version precedente"; journalctl -u facelogin -n 12 --no-pager; journalctl -u facelogin-moteur -n 12 --no-pager -q; systemctl stop facelogin facelogin-moteur 2>/dev/null
  for f in "${DEHORS[@]}"; do rm -f "$f"; [ ! -e "$B/autres$f" ] || cp -p "$B/autres$f" "$f"; done
  rm -rf $B/autres $D; mv $B $D; systemctl daemon-reload; systemctl start facelogin
  [ -e /etc/systemd/system/facelogin-moteur.service ] || ! getent passwd facelogin-moteur >/dev/null || userdel facelogin-moteur; rm -f $T; exit 1; }
trap 'back $?' EXIT
systemctl stop facelogin facelogin-moteur 2>/dev/null || true  # avant de changer ses limites, qui s'appliqueraient a la version en cours
copier; relancer
t() { "$BIN/facelogin-essai" pam facelogin-test "$U" "$1"; }
facelogin-verrouillage apercu > $T; chmod 644 $T
echo "faux mot de passe : refus attendu"; t refus
aide() { env -i PATH=/usr/bin:/bin PAM_TYPE=auth PAM_USER="$U" PAM_SERVICE=facelogin-test $D/service/facelogin-pam "$1"; }
echo "assistant apres un mot de passe accepte (vide ici : rien n'est memorise)"; aide mot-de-passe-ok </dev/null; echo "  ok"
if facelogin-ctl etat $U | grep -q enrolled=True; then
  sed -i 's/pam_facelogin.so visage/pam_facelogin.so test-verrou/' $T; grep -q test-verrou $T
  echo "visage : regardez l'ecran (60 s maximum)"; VISAGE=oui
  if ! t visage; then
    # Personne dans le cadre n'est pas une panne ; tout autre motif annule la mise a jour.
    journalctl -u facelogin -n 1 --no-pager -o cat | grep -qE "aucun visage détecté|désactivé pour|inclinez|recentrez|approchez|deux yeux" || false
    VISAGE="NON TESTE (personne dans le cadre, ou visage desactive pour ce compte)"
  fi
  if [ "$VISAGE" = oui ] && facelogin-ctl etat $U | grep -q "login=True.*secret=True"; then
    echo "connexion : le mot de passe descelle doit arriver (il n'est ni affiche ni garde)"
    [ "$(aide test-connexion | wc -c)" -gt 0 ] || { journalctl -u facelogin -n 1 --no-pager -o cat | grep -qE "aucun visage détecté|inclinez|recentrez|approchez|deux yeux"; echo "  NON TESTE : visage mal place"; }
    echo "  ok"; fi
  echo "abandon par GDM : la recherche doit s'arreter"
  timeout -s KILL 0.45 "$BIN/facelogin-essai" pam facelogin-test "$U" visage >/dev/null 2>&1 || true
  sleep 0.6; ! pgrep -f "facelogin-pam test-verrou" >/dev/null; echo "  ok"
else VISAGE="NON TESTE (aucun visage enregistre pour $U)"; fi
facelogin-ctl deverrouiller $U >/dev/null
if [ "${1:-}" = comptes ]; then bash $S/essai-comptes.sh $U; fi
trap - EXIT; rm -f $T; echo "installe ; essai du visage : $VISAGE"; facelogin-ctl etat $U
