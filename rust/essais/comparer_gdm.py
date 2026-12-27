"""Compare les outils GDM en Rust aux anciens scripts, sur des fichiers varies. usage : comparer_gdm.py DOSSIER_DES_BINAIRES ANCIENS
Les binaires sont compiles avec FACELOGIN_ESSAI_RACINE=. ; aucun fichier du systeme n'est touche."""
import os, random, shutil, stat, subprocess, sys, tempfile
NEW, OLD = map(os.path.abspath, sys.argv[1:3]); rnd = random.Random(int(sys.argv[3]) if len(sys.argv) > 3 else 1)
W = tempfile.mkdtemp(); T = ("gdm-password", "custom.conf")
B, E = "# >>> facelogin", "# <<< facelogin"
def prepare(d, pam, conf, code):
    for x in ("etc/pam.d", "etc/gdm3", "etc/facelogin", "usr/local/bin", "usr/local/sbin"): os.makedirs(f"{d}/{x}")
    open(f"{d}/etc/pam.d/gdm-password", "w").write(pam); open(f"{d}/etc/gdm3/custom.conf", "w").write(conf); os.chmod(f"{d}/etc/gdm3/custom.conf", 0o640)
    ctl = f"{d}/usr/local/bin/facelogin-ctl"; open(ctl, "w").write(f'#!/bin/sh\necho "ctl $# $*"; exit {code}\n'); os.chmod(ctl, 0o755)
    for n in ("verrouillage", "connexion"):
        s = open(f"{OLD}/facelogin-{n}").read(); assert s.count('"$(id -u)" = 0') == 1
        s = s.replace('"$(id -u)" = 0', "0 = 0").replace("/etc/", "./etc/"); open(f"{d}/usr/local/sbin/facelogin-{n}", "w").write(s); os.chmod(f"{d}/usr/local/sbin/facelogin-{n}", 0o755)
def files(d): return {os.path.relpath(os.path.join(r, f), d): (open(os.path.join(r, f)).read().rstrip("\n"), stat.S_IMODE(os.stat(os.path.join(r, f)).st_mode)) for r, _, fs in os.walk(d + "/etc") for f in fs}
def clean(r): return r[0], r[1].rstrip("\n")
def run(d, exe, args):
    p = subprocess.run([exe, *args], cwd=d, capture_output=True, text=True, env=dict(PATH=f"{d}/usr/local/bin:{d}/usr/local/sbin:/usr/bin:/bin"))
    return p.returncode, (p.stdout + p.stderr).replace("./etc", "/etc")
LINES = ["@include common-auth", "@include common-auth  ", "@include common-auth\t", "@include common-auth-x", " @include common-auth", "auth required pam_env.so", "", "# é", "@include common-account", "auth optional pam_gnome_keyring.so"]
CONF = ["[daemon]", "AutomaticLoginEnable=true", "  automaticloginenable = TRUE", "AutomaticLoginEnable=false", "AutomaticLogin=x", "#AutomaticLoginEnable=true", "AutomaticLoginEnable = true # x", "", "AutomaticLoginEnable\t=\ttrue"]
def pam():
    L = [rnd.choice(LINES) for _ in range(rnd.randint(0, 9))]
    for _ in range(rnd.choice((0, 0, 1, 2))): L.insert(rnd.randint(0, len(L)), "\n".join([B, *rnd.sample(LINES, 2), E]))
    return "\n".join(L) + "\n" * rnd.choice((0, 1, 1, 1, 3))
ACTIONS = [("verrouillage", a) for a in (["activer"], ["desactiver"], ["apercu"], ["compte-activer"], ["compte-activer", "bob"], [], ["x"])] + [("connexion", a) for a in (["activer"], ["activer", "bob"], ["desactiver"], ["desactiver", "bob"], [], ["x"])]
n = bad = 0
REAL = open("/etc/pam.d/gdm-password").read()
for i in range(120):
    p = REAL if i < 13 else pam(); c = "\n".join(rnd.choice(CONF) for _ in range(6)) + "\n"; code = rnd.choice((0, 0, 1))
    steps = [ACTIONS[i]] if i < 13 else rnd.choices(ACTIONS, k=3); A, Z = f"{W}/a{i}", f"{W}/z{i}"
    prepare(A, p, c, code); prepare(Z, p, c, code)
    for name, args in steps:
        a, z = run(A, f"{A}/usr/local/sbin/facelogin-{name}", args), run(Z, f"{NEW}/facelogin-{name}", args); n += 1
        if clean(a) != clean(z) or files(A) != files(Z): bad += 1; print("DIFFERENT", i, name, args, a, z, repr(p)); break
print(f"gdm : {n} actions comparees, {bad} differences")
shutil.rmtree(W); sys.exit(bad > 0)
