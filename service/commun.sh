# Fonctions partagees par installer.sh, maj.sh et desinstaller.sh (a charger avec "source").
D=/opt/facelogin; CRED=/etc/facelogin/key.cred; GREETER=/etc/gdm3/greeter.dconf-defaults
X=/usr/share/gnome-shell/extensions/facelogin@local
ICONE=/usr/share/icons/hicolor/scalable/apps/local.facelogin.Config.svg; LANCEUR=/usr/share/applications/local.facelogin.Config.desktop
PAMD=$(dirname "$(find /usr/lib /lib -name pam_unix.so -print -quit 2>/dev/null)"); M=$PAMD/pam_facelogin.so
# Fichiers installes hors de /opt/facelogin
DEHORS=("$M" /usr/local/bin/facelogin-ctl /usr/local/sbin/facelogin-verrouillage /usr/local/sbin/facelogin-connexion
        /etc/systemd/system/facelogin.service /etc/systemd/system/facelogin-moteur.service "$ICONE" "$LANCEUR" "$X/extension.js" "$X/metadata.json" "$X/stylesheet.css")

# Programmes : dossier "binaires" de l'archive (voir preparer.sh), sinon ceux compiles ici
BIN=$R/binaires; [ -d "$BIN" ] || BIN=$R/rust/target/release
PROGRAMMES=(facelogind facelogin-moteur facelogin-pam facelogin-ctl facelogin-verrouillage facelogin-connexion facelogin-reglages facelogin-essai libpam_facelogin.so)
complet() {  # verifie que tout est present et intact avant de toucher au systeme
  local f; for f in "${PROGRAMMES[@]}"; do [ -s "$BIN/$f" ] || { echo "programme absent : $f" >&2; return 1; }; done
  [ ! -e "$BIN/SHA256SUMS" ] || (cd "$BIN" && sha256sum -c --quiet SHA256SUMS >&2) || return 1
  (cd "$R/models" && sha256sum -c --quiet "$R/rust/modele/modeles.sha256" >&2) || return 1; }

icones() {  # sans cela, GNOME se fie a l'ancienne liste et n'affiche pas l'icone
  local t=/usr/share/icons/hicolor; touch $t; if command -v gtk-update-icon-cache >/dev/null; then gtk-update-icon-cache -q -f $t || true; fi; }
poser() { install -D -m "$1" "$2" "$3.new"; mv "$3.new" "$3"; }  # poser DROITS SOURCE CIBLE : remplace d'un seul coup

copier() {  # installe tous les fichiers du projet depuis $R
  local f; install -d -m 755 $D $D/service $D/gui $D/models "$X"
  getent passwd facelogin-moteur >/dev/null || useradd --system --user-group --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin facelogin-moteur
  for f in facelogind facelogin-moteur facelogin-pam; do poser 755 "$BIN/$f" $D/service/$f; done
  poser 755 "$BIN/facelogin-reglages" $D/gui/facelogin-reglages; poser 755 "$BIN/facelogin-ctl" /usr/local/bin/facelogin-ctl
  for f in verrouillage connexion; do poser 755 "$BIN/facelogin-$f" /usr/local/sbin/facelogin-$f; done
  for f in detection reconnaissance points; do poser 644 "$R/models/$f.flm" $D/models/$f.flm; done
  install -m 644 "$R"/rust/systemd/facelogin{,-moteur}.service /etc/systemd/system/
  install -m 644 "$R"/extension/facelogin@local/* "$X/"
  install -D -m 644 "$R/gui/local.facelogin.Config.svg" "$ICONE"; install -m 644 "$R/gui/local.facelogin.Config.desktop" "$LANCEUR"; icones
  poser 644 "$BIN/libpam_facelogin.so" "$M"
  [ -s $D/camera.json ] || { "$BIN/facelogin-moteur" camera > $D/camera.json.new && mv $D/camera.json.new $D/camera.json; }
  chmod 644 $D/camera.json
  # Restes de l'ancienne version Python
  rm -rf $D/src $D/.venv $D/service/__pycache__; rm -f $D/gui/facelogin_config.py $D/service/{facelogind,moteur}.py $D/models/*.{onnx,tflite}
  systemctl daemon-reload; }

relancer() {  # relance le service et son moteur
  systemctl stop facelogin facelogin-moteur 2>/dev/null || true; systemctl start facelogin; pret; }

pret() {  # attend que le service reponde ; il refuse toujours l'uid 0, ce qui suffit a le reconnaitre
  local i; for i in $(seq 40); do [[ "$(facelogin-ctl etat root 2>&1 || true)" != "NON reason=uid invalide"* ]] || return 0; sleep 0.5; done
  echo "le service ne répond pas" >&2; return 1; }
