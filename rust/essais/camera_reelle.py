"""Compare les deux moteurs sur les memes images de la vraie camera, gardees en memoire seulement ; puis essaie le vrai
programme Rust, camera comprise. usage : camera_reelle.py MOTEUR OUTIL RACINE"""
import json, os, pwd, socket, struct, subprocess, sys, tempfile, time
from pathlib import Path
R = Path(__file__).resolve().parents[2]; sys.path[:0] = [str(R / "reference/src"), str(R / "reference/service")]; sys.dont_write_bytecode = True
import numpy as np, facelogin as fl
eng = fl.Engine(); raw = []; cam = fl.Camera(); real = fl.shutter_closed
class Tee:
    def __init__(s, c): s.c = c
    def read(s): ok, f = s.c.read(); raw.append([np.array(f, np.uint8).reshape(cam.size[1], cam.size[0]), False]) if ok else None; return ok, f
    def release(s): s.c.release()
def shut(dev): v = real(dev); raw and raw[-1].__setitem__(1, v); return v
fl.shutter_closed = shut; T = [[], []]; old = []
with cam:
    cam.cap = Tee(cam.cap)
    for g in cam.lit(8): t = time.perf_counter(); n, o = eng.analyse(g); T[0].append(time.perf_counter() - t); old.append((id(raw[-1]), g, eng.hint, o))
print(f"actuel : {len(raw)} images reçues, {len(old)} analysées, visage exploitable sur {sum(o[3] is not None for o in old)}, masquée : {cam.blocked}")
p = subprocess.Popen([sys.argv[2], str(Path(sys.argv[3]) / "models"), "8"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
def ask(k, g, extra=b""): p.stdin.write(k + struct.pack("<II", g.shape[1], g.shape[0]) + g.tobytes() + extra); p.stdin.flush(); return json.loads(p.stdout.readline())
crc = lambda a: __import__("functools").reduce(lambda s, v: (s * 31 & 0xffffffff) ^ v, a.ravel().tolist(), 7)
want = {i: crc(g) for i, g, _, _ in old}; bad = 0
for k, x in enumerate(raw):
    b, c = ask(b"L", x[0], bytes([2 if k == 0 else int(x[1])])); bad += want.get(id(x)) != c
print(f"tri des images : {bad} différence(s) sur {len(raw)}")
E, flip, diff = {}, 0, 0
for _, g, hint, o in old:
    time.sleep(.03); r = ask(b"A", g); T[1].append(r["ms"] / 1e3); r = r["vu"]; f = r["visage"]; diff += r["consigne"] != hint or (f is None) != (o is None)
    if not (o and f): continue
    add = lambda k, a, b: E.setdefault(k, []).append((a, b))
    add("ressemblance", 1.0, float(o["v"] @ np.float32(f["v"]))); add("lacet", o["yaw"], f["lacet"]); add("pupille", o["pupil"], f["pupille"]); add("cotes", o["edge"], f["cotes"]); diff += (o["gaze"] is None) != (f["yeux"] is None)
    if o["gaze"] and f["yeux"]: add("yeux", min(o["gaze"]["open"]), min(f["yeux"])); add("inclinaison", o["gaze"]["up"], f["haut"])
print(f"consignes ou présence différentes : {diff} sur {len(old)}")
for k, s in (("pupille", fl.T_PUPIL), ("cotes", fl.T_EDGE), ("yeux", fl.T_OPEN)): flip += sum((a < s) != (b < s) for a, b in E.get(k, []))
for k, v in E.items(): a = np.array(v); print(f"  {k:13} médiane {np.median(a[:, 0]):6.3f}   écart max {np.abs(a[:, 0] - a[:, 1]).max():.1e}")
print(f"du mauvais côté d'un seuil : {flip}\ntemps d'analyse médian : actuel {np.median(T[0]) * 1e3:.1f} ms, Rust {np.median(T[1]) * 1e3:.1f} ms"); p.stdin.close(); del raw, old
# le vrai programme, avec son propre acces a la camera, compare a l'ancien
def session(cmd, seconds):
    with tempfile.TemporaryDirectory(prefix="fl") as t:
        q = subprocess.Popen(cmd, env=dict(PATH=os.environ["PATH"], RUNTIME_DIRECTORY=t, FACELOGIN_RACINE=str(Path(sys.argv[3]).resolve()), SERVICE_COMPTE=pwd.getpwuid(os.getuid()).pw_name, OPENCV_LOG_LEVEL="ERROR"), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        q.stdout.readline(); mem = lambda: int(next(l for l in open(f"/proc/{q.pid}/status") if l.startswith("VmRSS")).split()[1]) // 1024
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(t + "/socket"); a = time.monotonic(); s.sendall(json.dumps(dict(secondes=seconds)).encode() + b"\n"); first = face = None; n = m = 0; end = None
            for l in s.makefile("rb"):
                d = json.loads(l); now = time.monotonic() - a
                if "fin" in d: end = d; break
                n += 1; m += d["visage"] is not None; first = first or now; face = face or (now if d["visage"] else None)
        r = mem(); time.sleep(.3); q.kill(); q.wait(); return f"{n} images, visage sur {m}, première image {first or 0:.2f} s, premier visage {face or 0:.2f} s, fin {end}, mémoire {r} Mo"
print("programme actuel :", session([sys.executable, "-B", str(R / "reference/service/moteur.py")], 4)); print("programme Rust   :", session([sys.argv[1]], 4))
