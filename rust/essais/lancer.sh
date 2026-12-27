#!/bin/bash
# Verifie la version Rust et la compare a l'ancienne. usage : lancer.sh ; a besoin de cargo, gcc et libpam0g-dev
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."; R=$(dirname "$PWD")
T=$R/tools/rust; [ ! -d $T/cargo ] || { export RUSTUP_HOME=$T/rustup CARGO_HOME=$T/cargo; PATH=$T/cargo/bin:$PATH; }
B=target/essais; mkdir -p $B
# Memes sources, chemins relatifs au dossier d'essai
sed 's#"/opt/facelogin/service/facelogin-pam"#"./assistant"#' $R/reference/service/pam_facelogin.c > $B/ancien.c; grep -q '"./assistant"' $B/ancien.c
gcc -shared -fPIC -O2 -Wall -Wextra -Werror -o $B/ancien.so $B/ancien.c -lpam
gcc -shared -fPIC -Wall -Wextra -Werror -o $B/temoin.so essais/temoin.c -lpam
sed -e 's#"/run/facelogin/socket"#"./run/facelogin/socket"#; s#"/usr/bin/loginctl"#"./usr/bin/loginctl"#; s#"/proc/acpi#"./proc/acpi#' $R/reference/service/facelogin-pam > $B/ancien-assistant; chmod 755 $B/ancien-assistant
[ "$(grep -cE '"\./(run|usr|proc)' $B/ancien-assistant)" = 3 ]
FACELOGIN_ESSAI_RACINE=. FACELOGIN_ESSAI_ASSISTANT=./assistant cargo build -q --release --locked --target-dir $B/cargo
cp $B/cargo/release/{libpam_facelogin.so,facelogin-pam} $B/
../preparer.sh compiler; reglages/compiler.sh clippy -q --release --locked --all-targets -- -D warnings; cargo clippy -q --release --locked --all-targets -- -D warnings; cargo fmt --check
# La version a installer ne contient que les vrais chemins et n'exporte que les deux fonctions attendues
grep -qa /opt/facelogin/service/facelogin-pam target/release/libpam_facelogin.so; ! grep -qa '\./assistant' target/release/libpam_facelogin.so; ! grep -qa '\./run/facelogin' target/release/facelogin-pam
[ "$(nm -D --defined-only target/release/libpam_facelogin.so | awk '{print $3}' | sort | xargs)" = "pam_sm_authenticate pam_sm_setcred" ]
FACELOGIN_ESSAI_SANS_ATTENTE=1 cargo build -q --release --locked --example banc --target-dir $B/cargo
P=$R/.venv/bin/python; : > $B/echecs
essai() { local n=$1; shift; "$@" > $B/$n.txt 2>&1 || echo $n >> $B/echecs; }
essai pam /usr/bin/python3 essais/comparer.py $B & essai reel $P essais/service_reel.py target/release/facelogind &
essai gdm /usr/bin/python3 essais/comparer_gdm.py $B/cargo/release $R/reference/service $RANDOM &
essai regles cargo test -q --release --locked -p facelogin-gdm &
essai modele cargo test -q --release --locked -p facelogin-modele &
M=$R/tools/moteur-rust  # modeles convertis (modele/convertir.py) et portrait libre de droits, hors du depot
if [ -f "$M/portrait-nasa.png" ]; then
  cargo build -q --release --locked -p facelogin-moteur --example outil
  for i in 1 2; do essai moteur$i $P essais/comparer_moteur.py target/release/examples/outil $M/models $M/portrait-nasa.png $((RANDOM)) 200 & done
else echo "moteur non compare : $M absent"; fi
G=${GRAINE:-$RANDOM}; for i in 0 1 2 3; do essai service$i $P essais/comparer_service.py $B/cargo/release/examples/banc $((G + i)) 400 & done; wait
for n in modele regles gdm pam reel service{0,1,2,3} moteur{1,2}; do [ -f $B/$n.txt ] || continue; grep -v net_impl $B/$n.txt | tail -n 9; done; [ ! -s $B/echecs ] || { echo "ECHECS : $(xargs < $B/echecs)"; exit 1; }
echo "tout est bon"
