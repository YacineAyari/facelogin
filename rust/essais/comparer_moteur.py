"""Donne les memes images fabriquees a l'ancien moteur (Python, OpenCV) et au nouveau (Rust), etape par etape.
usage : comparer_moteur.py OUTIL MODELES PORTRAIT [GRAINE] [NOMBRE]    (PORTRAIT : une photo libre de droits, jamais la votre)"""
import json, struct, subprocess, sys, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "reference/src")); sys.dont_write_bytecode = True
import cv2, numpy as np, facelogin as fl
seed, N = int(sys.argv[4]) if len(sys.argv) > 4 else 0, int(sys.argv[5]) if len(sys.argv) > 5 else 300
rng = np.random.default_rng(seed); p = subprocess.Popen([sys.argv[1], sys.argv[2], "4"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
face = cv2.imread(sys.argv[3], 0)[0:300, 100:360]; bad = 0
def ask(k, g, extra=b"", size=None):
    p.stdin.write(k + struct.pack("<II", g.shape[1], g.shape[0]) + np.ascontiguousarray(g).tobytes() + extra); p.stdin.flush()
    return np.frombuffer(p.stdout.read(size), np.uint8) if size else json.loads(p.stdout.readline())
def need(ok, what):
    global bad
    if not ok: bad += 1; print("  ECHEC", what) if bad < 12 else None
def scene():
    W, H = [(400, 360), (640, 480), (640, 360), (340, 340)][rng.choice(4, p=[.6, .2, .1, .1])]; g = np.full((H, W), rng.uniform(0, 60), np.float32)
    for _ in range(rng.choice([0, 1, 2], p=[.04, .88, .08])):
        s = rng.uniform(.45, 1.5); M = cv2.getRotationMatrix2D((130, 150), rng.normal() * 10, s); M[:, 2] += [rng.uniform(.25, .75) * W - 130, rng.uniform(.3, .8) * H - 150]; M[0, 1] += rng.normal() * .06; M[:, :2] *= 1 + rng.normal(size=(2, 1)) * .04
        m = cv2.warpAffine(np.ones_like(face, np.float32), M, (W, H)); v = cv2.warpAffine(face.astype(np.float32), M, (W, H)); g = np.where(m > .99, v, g)
    x = np.linspace(-1, 1, W)[None] * rng.normal() * .3 + 1; g = np.maximum(g * x, 0) ** rng.uniform(.8, 1.2) * rng.uniform(.3, 1.3) + rng.normal(size=g.shape) * rng.uniform(0, 6)
    return cv2.GaussianBlur(np.clip(g, 0, 255), (0, 0), rng.uniform(.3, 1.8)).round().astype(np.uint8)

G = [scene() for _ in range(N)]; eng = fl.Engine()
for g in G[:N // 3]:  # etapes une par une
    H, W = g.shape; d = np.abs(ask(b"C", g, size=W * H).astype(int) - eng.clahe.apply(g).ravel()); need(d.max() <= 1 and (d > 0).mean() < .001, f"contraste {W}x{H} : {d.max()} {(d > 0).mean():.4f}")
    s = cv2.resize(cv2.GaussianBlur(g.astype(np.float32), (9, 9), 0), (100, 90), interpolation=cv2.INTER_AREA); a, b = float(np.abs(cv2.Laplacian(s, cv2.CV_32F)).mean()), ask(b"D", g); need(abs(a - b) < 1e-3 * max(a, 1), f"detail {W}x{H} : {a} {b}")
    M = cv2.getRotationMatrix2D((W * rng.random(), H * rng.random()), rng.normal() * 20, rng.uniform(.3, 2)); d = np.abs(ask(b"W", g, M.tobytes(), 128 * 128).astype(int) - cv2.warpAffine(g, M, (128, 128)).ravel()); need(d.max() <= 1 and (d > 0).mean() < .01, f"redressement : {d.max()} {(d > 0).mean():.4f}")
E, T, seen = {}, [[], []], {}
near = lambda k, a, b: E.setdefault(k, []).append(abs(a - b))
# les seuils du service : les deux moteurs doivent tomber du meme cote
sides = dict(pupille=[fl.T_PUPIL], cotes=[fl.T_EDGE], yeux=[fl.T_OPEN])
flips = {k: 0 for k in sides}; kept = 0
for i, g in enumerate(G):
    t = time.perf_counter(); n, o = eng.analyse(g); T[0].append((time.perf_counter() - t, g.shape, o)); r = ask(b"A", g); T[1].append(r["ms"] / 1e3); r = r["vu"]; seen[eng.hint] = seen.get(eng.hint, 0) + 1
    need(r["consigne"] == eng.hint, f"consigne {i} : {eng.hint!r} / {r['consigne']!r}"); need((r["cadre"] is None) == (eng.box is None) and (r["visage"] is None) == (o is None), f"presence {i}")
    if eng.box and r["cadre"]: [near("cadre", a, b) for a, b in zip(eng.box, r["cadre"])]
    f = r["visage"]
    if not (o and f): continue
    kept += 1; near("ressemblance", 1, float(o["v"] @ np.float32(f["v"]))); near("lacet", o["yaw"], f["lacet"]); need((f["yeux"] is None) == (o["gaze"] is None), f"points {i}")
    for k, a, b in (("pupille", o["pupil"], f["pupille"]), ("cotes", o["edge"], f["cotes"]), ("sature", o["sat"], f["sature"]), ("contraste", o["contrast"], f["contraste"])): near(k, a, b); flips[k] = flips.get(k, 0) + any((a < s) != (b < s) for s in sides.get(k, []))
    if o["gaze"] and f["yeux"]:
        for a, b in zip(o["gaze"]["open"], f["yeux"]): near("yeux", a, b); flips["yeux"] += (a < fl.T_OPEN) != (b < fl.T_OPEN)
        near("inclinaison", o["gaze"]["up"], f["haut"])
# tri des images : sequences de lumiere, clapet, images perdues
def lights():
    kind = rng.choice(["nuit", "jour", "continu", "couvert", "noir", "melange"]); base = np.clip(cv2.resize(face, (400, 360)).astype(np.float32), 0, 255); amb = dict(jour=rng.uniform(.1, .9), melange=rng.uniform(0, .5)).get(kind, 0); on = 0
    for j in range(60):
        on ^= 1; on ^= rng.random() < .06; g = base * (.6 if kind == "continu" else amb + .6 * on)
        if kind == "couvert" or (kind == "melange" and 20 < j < 32): g = np.full_like(base, 40. * on + 5)
        if kind == "noir": g = base * 0
        yield np.clip(g + rng.normal(size=g.shape) * 1.2 * (kind != "noir"), 0, 255).astype(np.uint8), bool(rng.random() < (.5 if kind == "melange" else .02) or (kind == "melange" and j > 50))
def crc(a):
    s = 7
    for v in a.ravel().tolist(): s = (s * 31 & 0xffffffff) ^ v
    return s
flow = 0
for _ in range(max(N // 40, 4)):
    L = list(lights()); it = iter(L); got = []; now = [None]
    class Cap:
        def read(self): now[0] = next(it, None); return (True, now[0][0]) if now[0] else (_ for _ in ()).throw(StopIteration)
        def release(self): pass
    cam = fl.Camera(); cam.cap, cam.size = Cap(), (400, 360); fl.shutter_closed = lambda _: now[0][1]; j = [0]; res = {}
    try:
        for out in cam.lit(60): res[id(now[0])] = crc(out)
    except (StopIteration, RuntimeError): pass
    for k, x in enumerate(L):
        b, c = ask(b"L", x[0], bytes([2 if k == 0 else int(x[1])])) if not (k == 0 and x[1]) else ask(b"L", x[0], b"\2"); flow += 1
        if b: need(cam.blocked and x is now[0], f"arret image {k} python={cam.blocked}"); break
        need(res.get(id(x)) == c, f"tri image {k}")
    else: need(not cam.blocked, "arret attendu")
p.stdin.close()
print(f"graine {seed} : {N} images, {kept} visages exploitables, {flow} images triees, {bad} echec(s)")
if "-v" in sys.argv:
    print("  consignes :", seen); [print(f"  {k:13} ecart max {max(v):.2e}  moyen {np.mean(v):.2e}") for k, v in E.items()]; print("  du mauvais cote d'un seuil :", flips); K = [i for i, x in enumerate(T[0]) if x[1] == (360, 400) and x[2]]; print(f"  temps median, 400x360 avec visage : actuel {np.median([T[0][i][0] for i in K]) * 1e3:.1f} ms, Rust {np.median([T[1][i] for i in K]) * 1e3:.1f} ms")
sys.exit(bool(bad))
