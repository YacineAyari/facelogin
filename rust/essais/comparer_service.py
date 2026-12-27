"""Rejoue les memes scenarios fabriques dans l'ancien service (Python) et le nouveau (Rust) : reponses, messages, etats
affiches, compteurs et fichiers chiffres doivent etre identiques. Sans camera ni droits. usage : comparer_service.py BANC [GRAINE] [NOMBRE]"""
import json, os, re, subprocess, sys, tempfile
from pathlib import Path
R = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(R / "reference/service")); sys.dont_write_bytecode = True
import numpy as np, facelogind as d
fl, seed, total = d.fl, int(sys.argv[2]) if len(sys.argv) > 2 else 0, int(sys.argv[3]) if len(sys.argv) > 3 else 400
rng, U = np.random.default_rng(seed), os.getuid()

# seuils identiques des deux cotes
src = (R / "rust/service/src/judge.rs").read_text() + (R / "rust/service/src/store.rs").read_text()
for mod, names in ((fl, "T_MATCH N_MATCH T_FRONT T_OPEN T_PUPIL T_EDGE T_FLAT"), (d, "UNKNOWN_FRAMES FLAT_FRAMES MAX_VECTORS FRONT_UP MAX_FAILS")):
    for n in names.split(): v = float(re.search(rf"const {n}: \w+ = ([\d.]+);", src)[1]); assert v == getattr(mod, n), (n, v, getattr(mod, n))
assert all(json.dumps(t, ensure_ascii=False) in src for p in fl.POSES for t in p) and json.dumps(d.FLAT, ensure_ascii=False) in src

unit = lambda x: x / np.linalg.norm(x)
ME, OTHER = unit(rng.normal(size=128)), unit(rng.normal(size=128))
near = lambda c, a: unit(a * c + (1 - a) * unit(rng.normal(size=128)))
FR = list(d.FRAMING) + ["aucun visage visible", "surexposé", "plusieurs visages visibles"]
def img(who="moi", yaw=0.0, eyes=.2, up=8.0, pupil=.5, edge=.4, hint="", sat=0.0, contrast=20.0, gaze=True):
    j = lambda x, s: float(x + rng.normal() * s)
    v = np.float32({"moi": lambda: near(ME, .88), "flou": lambda: near(ME, rng.uniform(.3, .7)), "autre": lambda: near(OTHER, .85)}[who]())
    return dict(consigne=hint, cadre=[.5, .5, .4], visage=dict(v=v.tolist(), lacet=j(yaw, .02), yeux=[j(eyes, .01), j(eyes, .01)] if gaze else None, haut=j(up, .5) if gaze else None, pupille=j(pupil, .03), cotes=j(edge, .03), sature=sat, contraste=contrast))
void = lambda hint: dict(consigne=hint, cadre=None, visage=None)
KINDS = [lambda: img(), lambda: img(), lambda: img("flou"), lambda: img("autre"), lambda: img("autre", yaw=.4), lambda: img(eyes=.05), lambda: img(yaw=.4), lambda: img(gaze=False), lambda: img(pupil=.24, edge=1), lambda: img(edge=.62, pupil=.38), lambda: void(str(rng.choice(FR))), lambda: img(hint=FR[0])]
def film():
    out = []
    for _ in range(rng.integers(0, 7)): k = KINDS[rng.integers(len(KINDS))]; out += [k() for _ in range(rng.choice([1, 2, 3, 5, 7, 24]))]
    if rng.random() < .08 and out: out.insert(int(rng.integers(len(out))), dict(arret=True))
    return out, str(rng.choice(["finie", "finie", "finie", "masquee", "panne"]))
def guided(cmd):
    who = "moi" if rng.random() < .85 else str(rng.choice(["autre", "flou"])); out = []
    P = dict(face=(0, 8), gauche=(.2, 8), droite=(-.2, 8), haut=(0, 24), bas=(0, -8), bouge=(.1, 8))
    for name in (("face", "gauche", "droite", "haut", "bas") if cmd == "enroll" else ("face", "bouge")):
        y, up = P[name]; flat = rng.random() < .06
        for _ in range(8): out += [KINDS[rng.integers(len(KINDS))]() for _ in range(rng.random() < .2)] + [img(who, y, up=up, **(dict(pupil=.24, edge=1) if flat else {}))]
        if rng.random() < .2: out += [img(who, -y * 2, up=up + 30), img(who, sat=.5), img(who, contrast=3)]
    if rng.random() < .1: out = out[:int(rng.integers(len(out)))]
    if rng.random() < .05: out.insert(int(rng.integers(len(out) + 1)), dict(arret=True))
    return out, str(rng.choice(["finie", "masquee"]))

# ancien service, image par image
now = {}; d.SETTLE = 0; d.time.sleep = lambda *_: None
def publish(state, uid=0): now["etat"] = state
d.publish = publish
class Cam:
    blocked = False; stop = staticmethod(lambda: False)
    def __enter__(self): return self
    def __exit__(self, *_): pass
def observe(cam, eng, seconds):
    while True:
        now["etats"].append(now["etat"]); f = next(now["images"], None)
        if f is None:
            cam.blocked = now["fin"] == "masquee"
            if now["fin"] == "panne": raise SystemExit("panne simulée")
            return
        if "arret" in f: now["parti"] = True; return
        eng.hint, eng.box, o = f["consigne"], f["cadre"], f["visage"]
        yield 1, o and dict(v=np.float32(o["v"]), yaw=o["lacet"], gaze=o["yeux"] and dict(open=o["yeux"], up=o["haut"]), pupil=o["pupille"], edge=o["cotes"], sat=o["sature"], contrast=o["contraste"])
fl.Camera, fl.observe = Cam, observe
def old(store, s):
    now.update(images=iter(s["images"]), fin=s["fin"], etats=[], parti=False); said = []; eng = type("E", (), dict(hint="", box=None))()
    try: r = d.handle(s["req"], s["peer"], store, eng, lambda t: said.append(t if isinstance(t, dict) else dict(info=t)), lambda: now["parti"])
    except (d.Refused, SystemExit) as e: r = dict(ok=False, reason=str(e))
    return json.loads(json.dumps(dict(rep=r, dit=said, etats=now["etats"] + [now["etat"]])))
def same(a, b):
    if isinstance(a, dict): return isinstance(b, dict) and a.keys() == b.keys() and all(same(a[k], b[k]) for k in a)
    if isinstance(a, list): return isinstance(b, list) and len(a) == len(b) and all(map(same, a, b))
    if isinstance(a, float) or isinstance(b, float): return isinstance(b, (int, float)) and abs(a - b) <= 1.01e-3 + 1e-9 if not isinstance(a, bool) else a is b
    return type(a) is type(b) and a == b

W = [("verify", 40), ("login", 12), ("test", 8), ("enroll", 7), ("improve", 9), ("status", 3), ("reset", 5), ("import", 4), ("store", 5), ("login-on", 4), ("login-off", 1), ("lock-on", 2), ("lock-off", 2), ("delete", 1), ("cancel", 2), ("autre", 1), (None, 1)]
names, weights = [w[0] for w in W], np.array([w[1] for w in W]) / sum(w[1] for w in W)
def request():
    cmd = names[rng.choice(len(names), p=weights)]; q = dict(uid=U)
    if cmd is not None: q["cmd"] = cmd
    if rng.random() < .05: q["uid"] = [0, -1, 2**31, 1.0, str(U), True, None, U + 1, 2**40][rng.integers(9)]
    if cmd in ("verify", "login", "test"): q["wait"] = [60, 60, 3, 1, 500, None, "9", 5.5, True][rng.integers(9)]; q |= dict(lock=[True, 1][rng.integers(2)]) if rng.random() < .3 else {}
    if cmd == "store": q["secret"] = ["pâsse \"\\ 🙂", "x" * 1024, "é" * 513, "", None, 5, "a\0b"][rng.integers(7)]
    if cmd == "import":
        v = [near(ME, .9).tolist() for _ in range(rng.choice([40, 8, 7, 201]))]; bad = rng.random()
        q |= dict(v=v, yaw=float(rng.normal() * .05)) if bad < .6 else [dict(v=v), dict(yaw=0.0), dict(v="x", yaw=0.0), dict(v=[[1.0]], yaw=0.0), dict(v=[[2 * a for a in x] for x in v], yaw=0.0), dict(v=v + [[0.0]], yaw=0.0), dict(v=v, yaw=None)][rng.integers(7)]
    im, fin = guided(cmd) if cmd in ("enroll", "improve") else film() if cmd in ("verify", "login", "test") else ([], "finie")
    return dict(peer=int(rng.choice([0, 0, 0, U, U, U + 7])), req=q, images=im, fin=fin)

with tempfile.TemporaryDirectory(prefix="fl") as t:
    A, B, key = Path(t, "a"), Path(t, "b"), os.urandom(32); A.mkdir(); B.mkdir(); (B / "cle").write_bytes(key); a, b = d.Store(A, key), d.Store(B, key)
    p = subprocess.Popen([sys.argv[1], str(B)], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True); seen = {}; sys.stdout.flush()
    keep = os.dup(1); os.dup2(os.open("/dev/null", os.O_WRONLY), 1); out = lambda *x: os.write(keep, (" ".join(map(str, x)) + "\n").encode())
    first = [dict(peer=0, req=dict(cmd="import", uid=U, v=[near(ME, .9).tolist() for _ in range(40)], yaw=0.0), images=[], fin="finie")]
    for i in range(total):
        s = first.pop() if first else request(); (B / "etat").unlink(missing_ok=True); now["etat"] = ""
        p.stdin.write(json.dumps(s) + "\n"); p.stdin.flush(); y = json.loads(p.stderr.readline()); x = old(a, s)
        what = f"graine {seed}, demande {i} : {s['req'].get('cmd')} peer={s['peer']} uid={s['req']['uid']!r}"
        if not same(x, y): k = next(k for k in x if not same(x[k], y[k])); out("ECHEC", what, k, "\n  ancien", str(x[k])[-600:], "\n  rust  ", str(y[k])[-600:]); os._exit(1)
        r = x["rep"]; seen[(s["req"].get("cmd"), r["ok"], r.get("reason", ""))] = seen.get((s["req"].get("cmd"), r["ok"], r.get("reason", "")), 0) + 1
        fa, fb = ({f.name for f in D.iterdir()} - {"cle", "etat"} for D in (A, B))
        if fa != fb: out("ECHEC", what, "fichiers", fa, fb); os._exit(1)
        for f in fa:
            assert (B / f).stat().st_mode & 0o777 == 0o600, f
            if f.endswith((".fails", "lock", ".login")): assert (A / f).read_bytes() == (B / f).read_bytes(), (what, f)
        # chaque version relit les fichiers de l'autre
        if f"{U}.face" in fa:
            m, n = a.load(U), b.load(U); assert m["v"].shape == n["v"].shape and np.allclose(m["v"], n["v"], atol=1e-6) and all(m[k] == n[k] if k == "name" else abs(m[k] - n[k]) < 1e-9 for k in ("name", "base", "yaw")), what
            if i % 7 == 0: (B / f"{U}.face").write_bytes((A / f"{U}.face").read_bytes())
            if i % 7 == 3: (A / f"{U}.face").write_bytes((B / f"{U}.face").read_bytes())
        if f"{U}.secret" in fa: assert a.load_secret(U) == b.load_secret(U), what
        if i % 50 == 25 and f"{U}.face" in fa:  # fichier modifie, tronque, ou d'un autre compte : meme refus
            raw = (A / f"{U}.face").read_bytes(); k = int(rng.integers(len(raw)))
            for bad in (raw[:k] + bytes([raw[k] ^ 1]) + raw[k + 1:], raw[:20], b""):
                for D in (A, B): (D / f"{U}.face").write_bytes(bad)
                q = dict(peer=U, req=dict(cmd="verify", uid=U), images=[], fin="finie"); p.stdin.write(json.dumps(q) + "\n"); p.stdin.flush(); y = json.loads(p.stderr.readline())["rep"]
                assert y == dict(ok=False, reason="données illisibles : clé changée ou fichier modifié"), (what, y)
            for D in (A, B): (D / f"{U}.face").write_bytes(raw)
        if f"{U}.face" not in fa and rng.random() < .3: first.append(dict(peer=0, req=dict(cmd="import", uid=U, v=[near(ME, .9).tolist() for _ in range(40)], yaw=0.0), images=[], fin="finie"))
    p.stdin.close(); p.wait()
    print_ = "\n".join(f"  {n:4} {k}" for k, n in sorted(seen.items(), key=str)) if "-v" in sys.argv else ""
    out(f"graine {seed} : {total} demandes identiques, {len(seen)} issues differentes" + ("\n" + print_ if print_ else ""))
