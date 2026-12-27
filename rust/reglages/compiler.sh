#!/bin/bash
# Lance cargo pour l'application de reglages. Si les paquets de developpement de GTK (libgtk-4-dev, libadwaita-1-dev)
# manquent, se lie directement aux bibliotheques deja installees : seuls des liens sont crees, dans target/liens.
# usage : compiler.sh ARGUMENTS_DE_CARGO
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
if ! pkg-config --exists libadwaita-1 gtk4 2>/dev/null; then
  L=$PWD/target/liens; mkdir -p "$L"; A=$(dirname "$(ldconfig -p | awk '/libgtk-4\.so\.1 /{print $NF; exit}')")
  lien() {  # lien NOM_POUR_CARGO BIBLIOTHEQUE VERSION
    [ -e "$A/lib$2.so.$3" ] || { echo "bibliotheque absente : $2" >&2; exit 1; }
    ln -sf "$A/lib$2.so.$3" "$L/lib$2.so"; export "SYSTEM_DEPS_$1_NO_PKG_CONFIG=1" "SYSTEM_DEPS_$1_SEARCH_NATIVE=$L" "SYSTEM_DEPS_$1_LIB=$2"; }
  for n in GTK4 GDK_4 GSK_4; do lien $n gtk-4 1; done
  lien LIBADWAITA_1 adwaita-1 0; lien GIO_2_0 gio-2.0 0; lien GLIB_2_0 glib-2.0 0; lien GOBJECT_2_0 gobject-2.0 0; lien CAIRO cairo 2
  lien CAIRO_GOBJECT cairo-gobject 2; lien PANGO pango-1.0 0; lien GDK_PIXBUF_2_0 gdk_pixbuf-2.0 0; lien GRAPHENE_GOBJECT_1_0 graphene-1.0 0
fi
exec "${CARGO:-cargo}" "$1" -p facelogin-reglages "${@:2}"
