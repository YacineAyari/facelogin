#!/bin/bash
# usage : lancer.sh DOSSIER ; essai de l'interface dans une session isolee, sans fenetre visible, themes clair et sombre en parallele
H=$(dirname "$(readlink -f "$0")"); B=$H/../../rust/target/release/examples/essai  # compile par rust/reglages/compiler.sh build --release --all-targets
[ -x $B ] || { echo "essai non compile"; exit 1; }
un() { I=$1/gui-$2; rm -rf "$I"; mkdir -p $I/run $I/out $I/home; chmod 700 $I/run
  env -u DISPLAY -u WAYLAND_DISPLAY HOME=$I/home XDG_CONFIG_HOME=$I/home/.config XDG_DATA_HOME=$I/home/.local/share XDG_CACHE_HOME=$I/home/.cache XDG_RUNTIME_DIR=$I/run ESSAI_OUT=$I/out SOMBRE=$3 GSK_RENDERER=cairo timeout 55 dbus-run-session -- bash -c "
  gnome-shell --headless --wayland --no-x11 --wayland-display=essai-0 --virtual-monitor 1280x900 >$I/shell.log 2>&1 & s=\$!
  for i in \$(seq 50); do [ -S $I/run/essai-0 ] && break; sleep .2; done; sleep 1
  WAYLAND_DISPLAY=essai-0 GDK_BACKEND=wayland timeout 40 $B $H/faux-ctl; kill \$s" > $I/log 2>&1; }
un $1 clair "" & un $1 sombre 1 & wait
for m in clair sombre; do echo "== $m"; grep -E '^ESSAI|panicked|^\(essai:' $1/gui-$m/log | cut -c1-200; done
