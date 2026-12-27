#!/bin/bash
# Retire completement Facelogin : service, cle, visages et mots de passe chiffres de tous les comptes.
set -u
R=$(dirname "$(readlink -f "$0")"); source "$R/service/commun.sh"
[ "$(id -u)" = 0 ] || { echo "Lancez : sudo ./desinstaller.sh"; exit 1; }
if [ "${1:-}" != --oui ]; then read -rp "Supprimer Facelogin et les visages de TOUS les comptes ? [o/N] " a; [ "$a" = o ] || exit 1; fi
# GDM d'abord : le mot de passe reste toujours utilisable.
[ ! -x /usr/local/sbin/facelogin-verrouillage ] || /usr/local/sbin/facelogin-verrouillage desactiver || exit 1
[ ! -e $GREETER ] || sed -i '/^# >>> facelogin$/,/^# <<< facelogin$/d' $GREETER
systemctl disable --now facelogin.service 2>/dev/null; systemctl stop facelogin-moteur.service 2>/dev/null
rm -f "${DEHORS[@]}"; rm -rf "$X"; icones; systemctl daemon-reload
if [ -e /etc/facelogin/custom.conf.orig ]; then echo "La connexion automatique avait été coupée ; réactivez-la dans Paramètres > Utilisateurs si besoin."; fi
rm -rf /opt/facelogin.precedent /opt/facelogin /etc/facelogin /var/lib/facelogin
getent passwd facelogin >/dev/null && userdel facelogin; getent passwd facelogin-moteur >/dev/null && userdel facelogin-moteur
echo "Facelogin est désinstallé."
