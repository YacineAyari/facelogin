#!/usr/bin/python3
"""Compare l'ancienne version (C et Python) et la version Rust : memes situations, memes resultats exiges.
Sans droits administrateur ni camera : faux service, faux loginctl, configuration PAM privee. Lance par essais/lancer.sh."""
import concurrent.futures as cf, ctypes as C, getpass, json, os, shutil, signal, socket, subprocess, sys, tempfile, threading, time
from pathlib import Path

B, UID, ME = Path(sys.argv[1]).resolve(), os.getuid(), getpass.getuser()
errors, count = [], 0

def check(name, old, new, want=None):
    global count; count += 1
    if old != new or (want is not None and new != want):
        errors.append(name); print(f"  ECHEC {name}\n     ancien  {str(old)[:300]}\n     rust    {str(new)[:300]}" + (f"\n     attendu {str(want)[:300]}" if want is not None else ""))

# ---------------------------------------------------------------- assistant
SESSION = {"User": str(UID), "Class": "user", "Type": "wayland", "Remote": "no", "LockedHint": "yes"}
LOCKED, OPEN = [SESSION], [{**SESSION, "LockedHint": "no"}]
OK = {"ok": True}
def case(mode="visage", answers=(OK,), sessions=LOCKED, lid="open", env={}, stdin=b"", delay=0, loginctl=None, args=None, raw=False):
    return locals()

def helper(binary, k):
    with tempfile.TemporaryDirectory(prefix="fl") as t:
        t = Path(t); (t / "run/facelogin").mkdir(parents=True); (t / "usr/bin").mkdir(parents=True)
        if k["lid"]: (t / "proc/acpi/button/lid/LID0").mkdir(parents=True); (t / "proc/acpi/button/lid/LID0/state").write_text(f"state:      {k['lid']}\n")
        for i, s in enumerate(k["sessions"]): (t / f"s{i}").write_text("".join(f"{a}={b}\n" for a, b in s.items()))
        sh = "#!/bin/sh\ncase $1 in list-sessions) " + (" ".join(f"echo '{i} x seat0';" for i in range(len(k["sessions"]))) or ":;") + ";; show-session) cat s$2;; esac\n"
        (t / "usr/bin/loginctl").write_text((k["loginctl"] or sh).replace("; ;;", ";;").replace(";;;", ";;")); (t / "usr/bin/loginctl").chmod(0o755)
        got, srv, stop = [], socket.socket(socket.AF_UNIX), []
        cwd = str(t / "run/facelogin/socket")
        def serve():
            time.sleep(k["delay"])
            if stop: return
            srv.bind(cwd); srv.listen(8)
            for a in k["answers"]:
                try: c, _ = srv.accept()
                except OSError: return
                with c:
                    q = c.makefile("rb").readline(); got.append(json.loads(q))
                    try: c.sendall(a if isinstance(a, bytes) else (json.dumps(a, ensure_ascii=len(got) % 2 == 0) + "\n").encode())
                    except OSError: pass
            srv.close()  # toute question de plus est refusee
        if k["answers"] is not None: th = threading.Thread(target=serve, daemon=True); th.start(); time.sleep(.02)
        env = {"PATH": "/usr/bin:/bin", "PAM_TYPE": "auth", "PAM_USER": ME, "PAM_SERVICE": "gdm-password", "PAM_RHOST": "", **k["env"]}
        t0 = time.monotonic()
        r = subprocess.run([binary, *(k["args"] if k["args"] is not None else [k["mode"]])], cwd=t, env={a: b for a, b in env.items() if b is not None}, input=k["stdin"], capture_output=True, timeout=30)
        dt = time.monotonic() - t0; stop.append(1); time.sleep(.02)
        return (min(r.returncode, 1), r.stdout, list(got)), dt

login = lambda s: case(sessions=OPEN, answers=({"ok": True, "secret": s},))
typed = lambda s, on=True, **k: case("mot-de-passe-ok", (OK, {"ok": True, "login": on}, OK), stdin=s, **k)
V = {"cmd": "verify", "uid": UID, "wait": 60, "lock": True}; L = {"cmd": "login", "uid": UID, "wait": 60}
R, S = {"cmd": "reset", "uid": UID}, {"cmd": "status", "uid": UID}
H = {
 "verrou reconnu": (case(), (0, b"", [V])), "verrou refuse": (case(answers=({"ok": False, "reason": "x"},)), (1, b"", [V])),
 "verrou : secret jamais ecrit": (case(answers=({"ok": True, "secret": "s"},)), (0, b"", [V])),
 "connexion": (login("pâsse \"\\ 🙂"), (0, "pâsse \"\\ 🙂".encode(), [L])), "connexion refusee avec secret": (case(sessions=OPEN, answers=({"ok": False, "secret": "s"},)), (1, b"", [L])),
 "connexion sans secret": (case(sessions=OPEN), (1, b"", [L])), "secret vide": (login(""), (1, b"", [L])), "secret nombre": (login(5), (1, b"", [L])), "secret null": (login(None), (1, b"", [L])),
 "secret liste": (login(["a"]), None), "secret 1024": (login("a" * 1024), (0, b"a" * 1024, [L])), "secret avec octet nul": (login("a\0b"), (0, b"a\0b", [L])),
 "secret echappe": (case(sessions=OPEN, answers=(b'{"ok":true,"secret":"\\ud83d\\ude42\\u00e9\\n"}\n',)), (0, "🙂é\n".encode(), [L])),
 "secret unicode invalide": (case(sessions=OPEN, answers=(b'{"ok":true,"secret":"\\ud800"}\n',)), (1, b"", [L])),
 "secret utf-8 invalide": (case(sessions=OPEN, answers=(b'{"ok":true,"secret":"\xff"}\n',)), (1, b"", [L])),
 "sans fin de ligne": (case(answers=(b'{"ok":true}',)), (0, b"", [V])), "deux lignes": (case(answers=(b'{"info":"x"}\n{"ok":true}\n',)), (1, b"", [V])),
 "cle en double": (case(answers=(b'{"ok":true,"ok":false}\n',)), (1, b"", [V])),
 "capot ferme": (case(lid="closed"), (1, b"", [])), "sans capot": (case(lid=None), (0, b"", [V])),
 "capot ferme, mot de passe": (typed(b"x", lid="closed"), (0, b"", [R, S, {"cmd": "store", "uid": UID, "secret": "x"}])),
 "service absent": (case(answers=None), (1, b"", [])), "service en retard, verrou": (case(delay=1), (1, b"", [])), "service en retard, connexion": (case(sessions=OPEN, answers=({"ok": True, "secret": "s"},), delay=1), (0, b"s", [L])),
 "autre service PAM": (case(sessions=OPEN, env={"PAM_SERVICE": "sudo"}), (1, b"", [])), "autre service PAM, verrouille": (case(env={"PAM_SERVICE": "sudo"}), None), "service PAM absent": (case(sessions=OPEN, env={"PAM_SERVICE": None}), (1, b"", [])),
 "a distance": (case(env={"PAM_RHOST": "10.0.0.1"}), (1, b"", [])), "PAM_RHOST absent": (case(env={"PAM_RHOST": None}), (0, b"", [V])),
 "PAM_TYPE account": (case(env={"PAM_TYPE": "account"}), (1, b"", [])), "PAM_TYPE absent": (case(env={"PAM_TYPE": None}), (1, b"", [])),
 "root": (case(env={"PAM_USER": "root"}), (1, b"", [])), "compte inconnu": (case(env={"PAM_USER": "personne-ici"}), (1, b"", [])), "compte vide": (case(env={"PAM_USER": ""}), (1, b"", [])), "compte absent": (case(env={"PAM_USER": None}), (1, b"", [])),
 "root, mot de passe": (typed(b"x", env={"PAM_USER": "root"}), (1, b"", [])), "a distance, mot de passe": (typed(b"x", env={"PAM_RHOST": "h"}), (1, b"", [])),
 "mode inconnu": (case("autre"), (1, b"", [])), "sans mode": (case(args=[]), (1, b"", [])), "deux arguments": (case(args=["visage", "visage"]), (1, b"", [])),
 "test-verrou": (case("test-verrou", sessions=[]), (0, b"", [V])), "test-connexion": (case("test-connexion", answers=({"ok": True, "secret": "s"},), env={"PAM_SERVICE": "x"}), (0, b"s", [L])),
 "loginctl en echec": (case(loginctl="#!/bin/sh\nexit 1\n", answers=({"ok": True, "secret": "s"},)), (0, b"s", [L])), "loginctl bloque": (case(loginctl="#!/bin/sh\nexec sleep 8\n"), (1, b"", [])), "loginctl absent": (case(loginctl="#!/absent\n"), (1, b"", [])),
 "mot de passe": (typed("pâsse \"\\ 🙂".encode()), (0, b"", [R, S, {"cmd": "store", "uid": UID, "secret": "pâsse \"\\ 🙂"}])), "mot de passe, octets nuls": (typed(b"abc\0\0"), (0, b"", [R, S, {"cmd": "store", "uid": UID, "secret": "abc"}])),
 "mot de passe, connexion desactivee": (typed(b"abc", False), (0, b"", [R, S])), "mot de passe vide": (typed(b""), (0, b"", [R])), "mot de passe nul": (typed(b"\0"), (0, b"", [R])),
 "mot de passe non utf-8": (typed(b"\xff\xfe"), (1, b"", [R])), "mot de passe trop long": (typed(b"a" * 5000), (0, b"", [R, S, {"cmd": "store", "uid": UID, "secret": "a" * 1025}])),
 "mot de passe, service absent": (case("mot-de-passe-ok", None, stdin=b"x"), (1, b"", [])), "mot de passe, espaces": (typed(b" a \n"), (0, b"", [R, S, {"cmd": "store", "uid": UID, "secret": " a \n"}])),
}
for n, a in {"vide": b"", "ligne vide": b"\n", "illisible": b"\xff\n", "pas du json": b"oui\n", "liste": b"[true]\n", "vrai seul": b"true\n", "ok nombre": b'{"ok":1}\n', "ok texte": b'{"ok":"true"}\n', "ok null": b'{"ok":null}\n',
             "ok imbrique": b'{"r":{"ok":true}}\n', "coupee": b'{"ok":tr', "suite illisible": b'{"ok":true}x\n', "imbrication profonde": b"[" * 100000 + b"\n", "tres longue": b"a" * 300000}.items():
    H[f"reponse {n}"] = (case(answers=(a,)), (1, b"", [V])); H[f"reponse {n}, connexion"] = (case(sessions=OPEN, answers=(a,)), (1, b"", [L]))
for k, v in (("User", "4242"), ("Class", "greeter"), ("Class", "manager"), ("Type", "tty"), ("Remote", "yes"), ("LockedHint", "no"), ("LockedHint", "")):
    H[f"session {k}={v}"] = (case(sessions=[{**SESSION, k: v}], answers=({"ok": True, "secret": "s"},)), (0, b"s", [L]))
H["session x11"] = (case(sessions=[{**SESSION, "Type": "x11"}]), (0, b"", [V])); H["deuxieme session verrouillee"] = (case(sessions=OPEN + [{**SESSION, "User": "7"}] + LOCKED), (0, b"", [V]))

# ---------------------------------------------------------------- module
SCRIPT = r"""#!/bin/bash
case $1 in
  ok) ;; secret) printf 'p\xc3\xa2sse \xff"';; nul) printf 'a\0b';; nul-fin) printf 'a\0';; long) head -c 1024 /dev/zero | tr '\0' a;; trop) head -c 1025 /dev/zero | tr '\0' a;;
  flot) head -c 5000000 /dev/zero | tr '\0' a;; refus) printf secret; exit 1;; code2) exit 2;; tue) printf secret; kill -9 $$;; interrompu) kill -INT $$;;
  env) env | grep -vE '^(PWD|SHLVL|_)=' | sort | tr '\n' ' ';; fd) for f in /proc/$$/fd/*; do n=${f##*/}; [ $n -gt 9 ] || printf '%s=%s ' $n "$(readlink $f | sed 's/[0-9]\{3,\}/N/')"; done;;
  lent) printf ab; sleep .3; printf cd;; attente) echo $$ > pid.tmp; mv pid.tmp pid; exec sleep 20;; visage) printf defaut;; "") printf vide;; *) printf '%s' "$1";;
esac
"""
RUN = r'''
import ctypes as C, os, signal, sys
class Conv(C.Structure): _fields_ = [("c", C.c_void_p), ("d", C.c_void_p)]
p = C.CDLL("libpam.so.0"); h = C.c_void_p()
p.pam_start_confdir.argtypes = [C.c_char_p, C.c_char_p, C.POINTER(Conv), C.c_char_p, C.POINTER(C.c_void_p)]; p.pam_set_item.argtypes = [C.c_void_p, C.c_int, C.c_char_p]
for f in (p.pam_authenticate, p.pam_setcred, p.pam_end): f.argtypes = [C.c_void_p, C.c_int]
user, rhost, sigchld = sys.argv[1].encode(), sys.argv[2].encode(), sys.argv[3]
NONE = C.CFUNCTYPE(C.c_int, C.c_int, C.c_void_p, C.c_void_p, C.c_void_p)(lambda *a: 19)
assert p.pam_start_confdir(b"essai", user or None, C.byref(Conv(C.cast(NONE, C.c_void_p), None)), os.getcwd().encode(), C.byref(h)) == 0
if rhost: p.pam_set_item(h, 4, rhost)
os.dup2(os.open("/etc/hostname", os.O_RDONLY), 7)  # descripteur herite volontairement : ne doit pas passer a l'assistant
if sigchld == "ignore": signal.signal(signal.SIGCHLD, signal.SIG_IGN)
a = p.pam_authenticate(h, 0); print(a, p.pam_setcred(h, 8), flush=True); p.pam_end(h, a)
'''
def module(so, mode, user=ME, rhost="", sigchld="", script=SCRIPT, mod=0o755):
    with tempfile.TemporaryDirectory(prefix="fl") as t:
        t = Path(t); (t / "run.py").write_text(RUN); arg = "" if mode is None else f" {mode}"
        if script: (t / "assistant").write_text(script); (t / "assistant").chmod(mod)
        # le module suivant recoit le mot de passe ; il ne tourne que si le premier reussit
        (t / "essai").write_text(f"auth [success=ok default=die] {so}{arg}\nauth required {B}/temoin.so\n")
        p = subprocess.Popen([sys.executable, "-I", "run.py", user, rhost, sigchld], cwd=t, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if mode == "attente":
            for _ in range(200):
                if (t / "pid").exists(): break
                time.sleep(.02)
            pid = int((t / "pid").read_text()); alive = os.path.exists(f"/proc/{pid}"); p.kill(); p.wait(); p.stdout.close(); p.stderr.close(); time.sleep(.2)
            return alive, os.path.exists(f"/proc/{pid}") and "State:\tZ" not in Path(f"/proc/{pid}/status").read_text()
        out, err = p.communicate(timeout=20)
        return p.returncode, out, (t / "jeton").read_bytes() if (t / "jeton").exists() else None
M = {m: dict(mode=m) for m in ("ok", "secret", "nul", "nul-fin", "long", "trop", "flot", "refus", "code2", "tue", "interrompu", "env", "fd", "lent", "attente", None)}
M |= {"a distance": dict(mode="env", rhost="10.0.0.1"), "sans utilisateur": dict(mode="secret", user=""), "SIGCHLD ignore": dict(mode="secret", sigchld="ignore"), "assistant absent": dict(mode="ok", script=None),
      "assistant non executable": dict(mode="ok", mod=0o644), "assistant illisible": dict(mode="ok", script="#!/absent\n"), "utilisateur etrange": dict(mode="env", user="a b=c")}

with cf.ThreadPoolExecutor(12) as ex:
    h = {n: [ex.submit(helper, str(B / b), k) for b in ("ancien-assistant", "facelogin-pam")] for n, (k, _) in H.items()}
    m = {n: [ex.submit(module, str(B / b), **k) for b in ("ancien.so", "libpam_facelogin.so")] for n, k in M.items()}
    for n, f in h.items():
        (a, ta), (b, tb) = (x.result() for x in f); check(f"assistant : {n}", a, b, H[n][1])
        if abs(ta - tb) > 1.5: check(f"assistant : {n}, duree", round(ta, 1), round(tb, 1))
    res = {n: [x.result() for x in f] for n, f in m.items()}
    for n, (a, b) in res.items(): check(f"module : {n}", a, b)
g = lambda n: res[n][1]
# jeton : "=" suivi du mot de passe transmis ; vide si aucun
for n, want in {"ok": b"", "secret": b"=p\xc3\xa2sse \xff\"", "long": b"=" + b"a" * 1024, "lent": b"=abcd", "SIGCHLD ignore": None}.items():
    if want is not None: check(f"module : {n}, valeur", None, None if g(n)[1].startswith(b"0 ") and g(n)[2] == want else g(n))
check("module : l'assistant ne survit pas a GDM", None, None if g("attente") == (True, False) else g("attente"))
for n in ("nul", "nul-fin", "trop", "flot", "refus", "code2", "tue", "interrompu", "assistant absent", "assistant non executable", "assistant illisible"): check(f"module : {n} refuse", None, None if g(n)[1].startswith(b"7") and g(n)[2] is None else g(n))
print("fd   :", g("fd")[2]); print("env  :", g("env")[2])
print(f"{count} controles, {len(errors)} echec(s)"); sys.exit(bool(errors))
