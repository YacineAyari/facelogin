#!/bin/bash
# Compile Facelogin (sans droits administrateur). usage :
#   preparer.sh compiler   programmes dans rust/target/release, pour service/mettre-a-jour.sh et installer.sh
#   preparer.sh archive    archive prete a installer, sans compilateur ni telechargement : facelogin-VERSION-x86_64.tar.gz
# Il faut Rust 1.75 ou plus recent, gcc, libpam0g-dev, et models/*.flm (rust/modele/convertir.py).
set -euo pipefail
R=$(dirname "$(readlink -f "$0")"); T=$R/tools/rust; cd "$R/rust"
[ ! -x "$T/cargo/bin/cargo" ] || { export RUSTUP_HOME=$T/rustup CARGO_HOME=$T/cargo; PATH=$T/cargo/bin:$PATH; }
case "${1:-}" in compiler|archive) ;; *) sed -n 2,5p "$R/preparer.sh"; exit 1;; esac
O=target/release
if [ "$1" = archive ]; then  # programmes a part, sans les chemins de cet ordinateur (ils contiennent le nom du compte)
  export CARGO_TARGET_DIR=$PWD/target/archive; O=target/archive/release
  export RUSTFLAGS="--remap-path-prefix=$PWD=facelogin --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=rustup"; fi
cargo build -q --release --locked; reglages/compiler.sh build -q --release --locked --all-targets
cp $O/examples/essai $O/facelogin-essai-fenetre
[ "$1" = archive ] || exit 0
source "$R/service/commun.sh"; BIN=$R/rust/$O; complet
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1); N=facelogin-$V-x86_64; W=$(mktemp -d); trap 'rm -rf "$W"' EXIT; P=$W/$N
mkdir -p "$P"/{binaires,models,gui,rust/modele,rust/systemd}
(cd $O && cp "${PROGRAMMES[@]}" facelogin-essai-fenetre "$P/binaires/"); (cd "$P/binaires" && sha256sum -- * > ../SHA256SUMS && mv ../SHA256SUMS .)
cp "$R"/models/{detection,reconnaissance,points}.flm "$P/models/"; cp modele/modeles.sha256 "$P/rust/modele/"; cp systemd/* "$P/rust/systemd/"
cp "$R"/gui/local.facelogin.Config.* "$P/gui/"; mkdir -p "$P/extension"; cp -r "$R/extension/facelogin@local" "$P/extension/"; cp -r "$R/service" "$P/"
cp "$R"/{installer.sh,desinstaller.sh,README.md,LICENSE} "$P/"; [ ! -e "$R/LICENCES-TIERS.md" ] || cp "$R/LICENCES-TIERS.md" "$P/"
tar -C "$W" --owner=root:0 --group=root:0 --sort=name -czf "$R/$N.tar.gz" "$N"; ls -lh "$R/$N.tar.gz" | awk '{print $5, $NF}'
