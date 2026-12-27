#!/bin/bash
# usage : lancer.sh DOSSIER_TEMPORAIRE ; lance les modes verrouillage et connexion en parallele
B=$1; H=$(dirname "$(readlink -f "$0")")
un() { I=$B/$1; rm -rf "$I"; E=$I/home/.local/share/gnome-shell/extensions; mkdir -p $I/run $I/out $E/essai@local; chmod 700 $I/run; cp $H/metadata.json $H/extension.js $E/essai@local/; cp -r "$H/../facelogin@local" $E/
  env -u DISPLAY -u WAYLAND_DISPLAY -u XDG_SESSION_ID HOME=$I/home XDG_DATA_HOME=$I/home/.local/share XDG_CONFIG_HOME=$I/home/.config XDG_CACHE_HOME=$I/home/.cache XDG_RUNTIME_DIR=$I/run FACELOGIN_ETAT=$I/etat FACELOGIN_SOCKET=$I/sock ESSAI_OUT=$I/out timeout 50 dbus-run-session -- bash -c "
  gsettings set org.gnome.shell enabled-extensions \"['facelogin@local','essai@local']\"; gsettings set org.gnome.shell welcome-dialog-last-shown-version 99
  timeout 45 gnome-shell --mode=$1 --headless --wayland --no-x11 --wayland-display=essai-0 --virtual-monitor 1280x800" > $I/log 2>&1; }
un user & un gdm & wait
for m in user gdm; do echo "== $m"; grep -E 'ESSAI' $B/$m/log | sed 's/.*ESSAI/ESSAI/' | cut -c1-200; done
