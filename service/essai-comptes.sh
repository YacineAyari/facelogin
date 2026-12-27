#!/bin/bash
# Essai a plusieurs comptes, lance par maj.sh : cree le compte temporaire facelogin-essai, puis le supprime toujours.
# usage (root) : essai-comptes.sh UTILISATEUR_PRINCIPAL ; suppose /etc/pam.d/facelogin-test en place
set -euo pipefail
U=$1; N=facelogin-essai; R=$(dirname "$(dirname "$(readlink -f "$0")")"); source "$R/service/commun.sh"
[ "$(id -u)" = 0 ]; ! id $N >/dev/null 2>&1 || { echo "le compte $N existe deja, essai annule"; exit 1; }
[ ! -e /home/$N ] || { echo "/home/$N existe deja, essai annule"; exit 1; }
W=$(mktemp -d /tmp/facelogin-essai.XXXXXX)
fin() { set +e; [ -z "${V:-}" ] || { facelogin-ctl supprimer $N >/dev/null; pkill -KILL -u $V; sleep 0.5; userdel -r $N 2>/dev/null; rm -f /var/lib/AccountsService/users/$N; }; rm -rf $W
  id $N >/dev/null 2>&1 && echo "ATTENTION : compte $N non supprime" || echo "  compte temporaire supprime"; }
trap fin EXIT
useradd -m -s /usr/sbin/nologin $N; V=$(id -u $N); P=$(id -u $U); echo "essai a plusieurs comptes : $U=$P, $N=$V"
cp "$BIN/facelogin-essai" $W/essai; chmod 755 $W $W/essai; mkdir -m 700 $W/run; chown $N $W/run
lui() { runuser -u $N -- $W/essai demande "$1"; }; root() { $W/essai demande "$1"; }
ck() { if [[ "$2" == $3 ]]; then echo "  ok     $1"; else echo "  ECHEC  $1 : $2"; exit 1; fi; }
ck "nouveau compte vierge" "$(lui "{\"cmd\":\"status\",\"uid\":$V}")" '*"enrolled":false*'
for c in status verify cancel lock-off delete enroll; do ck "$c sur $U refuse" "$(lui "{\"cmd\":\"$c\",\"uid\":$P}")" '{"ok":false,*'; done
for c in enroll delete lock-on login-on; do ck "$c sans administrateur refuse" "$(lui "{\"cmd\":\"$c\",\"uid\":$V}")" '*root*'; done
ck "donnees chiffrees illisibles" "$(runuser -u $N -- ls /var/lib/facelogin 2>&1 || true)" '*ermission*'
echo "  sans visage enregistre : mot de passe direct"; T0=$(date +%s%N); $W/essai pam facelogin-test $N refus; ck "delai court" "$(( ($(date +%s%N)-T0)/1000000 < 4000 ))" 1
# interruption croisee
root "{\"cmd\":\"verify\",\"uid\":$P,\"wait\":3}" > $W/r & sleep 0.4; lui "{\"cmd\":\"cancel\",\"uid\":$V}" >/dev/null; wait $!
ck "n'interrompt pas la recherche de $U" "$(grep -c interrompue $W/r || true)" 0
AVANT=$(root "{\"cmd\":\"status\",\"uid\":$P}")
# profil artificiel : la personne devant l'ecran ne doit pas ouvrir ce compte
ck "profil du 2e compte" "$($W/essai profil $V)" '{"ok":true}'
R=$(root "{\"cmd\":\"verify\",\"uid\":$V,\"wait\":4}"); ck "le visage devant l'ecran n'ouvre pas $N ($R)" "$R" '{"ok":false*'
ck "desactiver son verrouillage" "$(lui "{\"cmd\":\"lock-off\",\"uid\":$V}")" '{"ok":true}'
ck "verrouillage refuse pour $N" "$(root "{\"cmd\":\"verify\",\"uid\":$V,\"wait\":3,\"lock\":true}")" '*pour ce compte*'
ck "$U inchange" "$(root "{\"cmd\":\"status\",\"uid\":$P}")" "$AVANT"
facelogin-verrouillage compte-activer $N >/dev/null; ck "reactiver" "$(lui "{\"cmd\":\"status\",\"uid\":$V}")" '*"lock":true*'
facelogin-ctl supprimer $N >/dev/null; ck "suppression sans effet sur $U" "$(root "{\"cmd\":\"status\",\"uid\":$P}")" "$AVANT"
cp "$BIN/facelogin-essai-fenetre" $W/fenetre; chmod 755 $W/fenetre
G=$(cd / && runuser -u $N -- env -i PATH=/usr/bin:/bin HOME=/home/$N USER=$N LOGNAME=$N LANG=${LANG:-C.UTF-8} XDG_RUNTIME_DIR=$W/run GSK_RENDERER=cairo timeout 30 dbus-run-session -- bash -c "
  gnome-shell --headless --wayland --no-x11 --wayland-display=essai-0 --virtual-monitor 1280x900 >/dev/null 2>&1 & for i in \$(seq 60); do [ -S $W/run/essai-0 ] && break; sleep .2; done; sleep 1
  WAYLAND_DISPLAY=essai-0 GDK_BACKEND=wayland timeout 15 $W/fenetre etat; kill %1" 2>/dev/null | grep ^GUI || true)
ck "application ouverte par $N" "$G" 'GUI Aucun visage enregistré | Enregistrer mon visage | false'
