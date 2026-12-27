#!/bin/bash
# Premiere installation de Facelogin. En cas d'echec, tout est retire et GDM garde sa configuration.
set -euo pipefail
R=$(dirname "$(readlink -f "$0")"); source "$R/service/commun.sh"
stop() { echo "Installation impossible : $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || stop "lancez : sudo ./installer.sh"
[ ! -e $D ] || stop "Facelogin est déjà installé. Pour le mettre à jour : service/mettre-a-jour.sh"

echo "1/5 Vérifications"
command -v apt-get >/dev/null && [ -f /etc/gdm3/custom.conf ] && [ -f $GREETER ] || stop "il faut Ubuntu (ou un dérivé) avec GDM"
V=$(gnome-shell --version 2>/dev/null | grep -oE '[0-9]+' | head -1 || true); grep -q "\"$V\"" "$R/extension/facelogin@local/metadata.json" || stop "GNOME Shell ${V:-absent} n'est pas pris en charge"
[ "$(uname -m)" = x86_64 ] || stop "seuls les processeurs x86_64 sont pris en charge"
complet || stop "fichiers absents ou abîmés. Utilisez une archive complète, ou lancez ./preparer.sh compiler"
[ "$(grep -cE '^@include common-auth[[:space:]]*$' /etc/pam.d/gdm-password)" = 1 ] || stop "/etc/pam.d/gdm-password a une structure inattendue"
"$BIN/facelogin-moteur" camera || stop "aucune caméra infrarouge compatible"
DEBUT=$(date +%s); W=$(mktemp -d); T=/etc/pam.d/facelogin-test
trap 'c=$?; trap - EXIT; echo "ECHEC (code $c) : retrait de Facelogin"; journalctl -u facelogin --since "@$DEBUT" -n 15 --no-pager -q 2>/dev/null; rm -rf $T $W; "$R/desinstaller.sh" --oui; exit 1' EXIT

echo "2/5 Paquets système"; export DEBIAN_FRONTEND=noninteractive
P=(libgtk-4-1 libadwaita-1-0 libpam0g dconf-cli pkexec)
[ "$(dpkg-query -W -f='${db:Status-Status}\n' "${P[@]}" 2>/dev/null | grep -cx installed)" = ${#P[@]} ] || {
  echo "  installation en cours, plusieurs minutes possibles"
  # Sans acces au terminal : avec sudo-rs et un tube (| tee), apt-get se retrouvait suspendu a la fin.
  A=(-qq -o Dpkg::Use-Pty=0 -o DPkg::Lock::Timeout=300)
  setsid --wait apt-get update "${A[@]}" </dev/null
  setsid --wait apt-get install -y --no-remove "${A[@]}" "${P[@]}" </dev/null >/dev/null; }

echo "3/5 Service"; install -d -m 755 $D
getent passwd facelogin >/dev/null || useradd --system --user-group --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin facelogin
copier; chown -R root:root $D; chmod -R u=rwX,go=rX $D
install -d -m 700 /etc/facelogin
if systemd-creds has-tpm2 -q 2>/dev/null || systemd-analyze has-tpm2 -q 2>/dev/null; then CLE=(--with-key=host+tpm2 --tpm2-device=auto --tpm2-pcrs=7); echo "  clé scellée dans la puce TPM"
else CLE=(--with-key=host); echo "  ATTENTION : pas de puce TPM utilisable, la clé est seulement liée à ce système (protection plus faible)"; fi
head -c 32 /dev/urandom | systemd-creds encrypt --name=facelogin-key "${CLE[@]}" - $CRED; chmod 600 $CRED
echo "  essai de la caméra : regardez l'écran"; $D/service/facelogin-moteur essai-camera
systemctl enable -q facelogin; relancer

echo "4/5 Essais avant de modifier GDM"
U=$(id -nu "${SUDO_UID:-${PKEXEC_UID:-0}}"); [ "$U" != root ] || U=$(getent passwd | awk -F: '$3>=1000 && $3<60000 {print $1; exit}'); [ -n "$U" ] || stop "aucun compte utilisateur"
t() { "$BIN/facelogin-essai" pam facelogin-test "$U" "$1"; }
base() { facelogin-verrouillage apercu > $T; chmod 644 $T; }
base; echo "  faux mot de passe : refus attendu"; t refus
for v in absent en_echec; do base; sed -i -e 's/^@include common-auth$/auth required pam_permit.so/' -e 's/ expose_authtok//' $T
  if [ $v = absent ]; then sed -i 's/pam_facelogin.so visage/pam_facelogin_absent.so/' $T; else sed -i 's/pam_facelogin.so visage/pam_facelogin.so invalide/' $T; fi
  echo "  module $v : le mot de passe reste utilisable"; t visage; done
rm -f $T

echo "5/5 Écrans de connexion et de verrouillage"
cp -p $GREETER /etc/facelogin/greeter.dconf-defaults.orig
[ -z "$(tail -c1 $GREETER)" ] || echo >> $GREETER
printf "# >>> facelogin\n[org/gnome/shell]\nenabled-extensions=['facelogin@local']\n# <<< facelogin\n" >> $GREETER
dconf compile $W/dconf /usr/share/gdm/dconf
facelogin-verrouillage activer
trap - EXIT; rm -rf $W
echo; echo "Facelogin est installé. Redémarrez l'ordinateur, puis ouvrez l'application « Facelogin » pour enregistrer votre visage."
