"""Essaie les vrais programmes relies entre eux (service Rust, moteur Python) avec une fausse camera. Sans droits.
usage : service_reel.py FACELOGIND"""
import concurrent.futures as cf, json, os, pwd, signal, socket, subprocess, sys, tempfile, textwrap, threading, time
from pathlib import Path
R = Path(__file__).resolve().parents[2]; sys.path.insert(0, str(R / "reference/service")); sys.dont_write_bytecode = True
import numpy as np, facelogind as d
BIN, U, ME = str(Path(sys.argv[1]).resolve()), os.getuid(), pwd.getpwuid(os.getuid()).pw_name
rng = np.random.default_rng(0); V = rng.normal(size=128); V /= np.linalg.norm(V)
FAUX = textwrap.dedent(f"""
    import sys, os, time, json; sys.dont_write_bytecode = True; sys.path.insert(0, {str(R / "reference/service")!r})
    import numpy as np, moteur; fl = moteur.fl; T = os.environ["RUNTIME_DIRECTORY"]
    class E: hint, box = "", (.5, .5, .4)
    class Cam:
        blocked, stop = False, staticmethod(lambda: False)
        def __enter__(s): open(T + "/camera", "w").close(); return s
        def __exit__(s, *a): os.unlink(T + "/camera")
    def observe(cam, eng, n):
        end = time.monotonic() + n; f = json.load(open(T + "/scene"))
        if f.get("panne"): sys.exit("caméra infrarouge inaccessible")
        while time.monotonic() < end and not cam.stop():
            time.sleep(.03); cam.blocked = f.get("masquee", False)
            if cam.blocked: return
            yield 1, None if f.get("vide") else dict(v=np.float32(f["v"]), yaw=0.0, gaze=dict(open=[.2, .2], up=8.0), pupil=.5, edge=f.get("cotes", .4), sat=0.0, contrast=20.0)
    fl.Engine, fl.Camera, fl.observe = E, Cam, observe; moteur.main()""")
def need(ok, what):
    if not ok: raise AssertionError(what)
class Banc:
    """Un service, et un moteur : le vrai, ou une fonction qui repond a sa place."""
    def __init__(self, faux=None, moteur=True, env={}, menv={}):
        self.t = tempfile.TemporaryDirectory(prefix="fl"); t = self.p = Path(self.t.name); [(t / n).mkdir() for n in ("run", "etat", "cle", "mot")]
        key = os.urandom(32); (t / "cle/facelogin-key").write_bytes(key); self.store = d.Store(t / "etat", key); self.scene(v=V.tolist()); self.procs = []
        self.store.save(U, dict(v=np.repeat(V[None], 40, 0).astype(np.float32), yaw=0.0)); self.log = open(t / "journal", "w+"); base = {k: v for k, v in os.environ.items() if k in ("PATH", "LANG")}
        if faux: self.srv = socket.socket(socket.AF_UNIX); self.srv.bind(str(t / "mot/socket")); self.srv.listen(4); threading.Thread(target=self.fausse, args=(faux,), daemon=True).start()
        elif moteur: self.moteur = self.run([sys.executable, "-c", FAUX], base | dict(RUNTIME_DIRECTORY=str(t / "mot"), SERVICE_COMPTE=ME) | menv)
        self.service = self.run([BIN], base | dict(RUNTIME_DIRECTORY=str(t / "run"), STATE_DIRECTORY=str(t / "etat"), CREDENTIALS_DIRECTORY=str(t / "cle"), MOTEUR_SOCKET=str(t / "mot/socket"), MOTEUR_COMPTE=ME) | env)
        for _ in range(200):
            if (t / "run/socket").exists(): break
            time.sleep(.02)
    def run(self, a, env): p = subprocess.Popen(a, env=env, stdout=self.log, stderr=self.log, cwd="/"); self.procs.append(p); return p
    def fausse(self, f):
        while True:
            try: c, _ = self.srv.accept()
            except OSError: return
            with c: c.makefile("rb").readline(); f(c)
    def scene(self, **k): (self.p / "mot/scene.tmp").write_text(json.dumps(dict(v=V.tolist()) | k)); os.replace(self.p / "mot/scene.tmp", self.p / "mot/scene")
    def raw(self, data, close=True, timeout=20):
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(timeout); s.connect(str(self.p / "run/socket"))
            try: s.sendall(data)
            except BrokenPipeError: pass
            try: return json.loads(s.makefile("rb").readline() or b"null")
            except ConnectionResetError: return None
    def ask(self, cmd, **k): return self.raw((json.dumps(dict(cmd=cmd, uid=U) | k) + "\n").encode())
    def camera(self): return (self.p / "mot/camera").exists()
    def allumee(self):  # attend que la fausse camera demarre, meme sur une machine chargee
        for _ in range(500):
            if self.camera(): time.sleep(.2); return self.camera()
            time.sleep(.02)
        return False
    def etat(self): return json.loads((self.p / "run/etat").read_text())["etat"]
    def journal(self): return (self.p / "journal").read_text()
    def __enter__(self): return self
    def __exit__(self, *_): [p.kill() for p in self.procs]; [p.wait() for p in self.procs]; self.t.cleanup()

def normal():
    with Banc() as b:
        t = time.monotonic(); r = b.ask("verify"); need(r == dict(ok=True, reason="") and b.etat() == "ok", r); need(b.ask("status") == dict(ok=True, enrolled=True, fails=0, max=5, login=False, lock=True, secret=False), "status")
        time.sleep(.2); need(not b.camera(), "camera restee allumee"); need((b.p / "run/etat").stat().st_mode & 0o777 == 0o644 and (b.p / "etat/1.x").parent.stat(), "droits")
        b.scene(vide=True); r = b.ask("verify"); need("aucun visage" in r["reason"] and b.etat() == "absent", r)
        b.scene(masquee=True); need("masquée" in b.ask("verify")["reason"] and b.etat() == "cache", "masquee"); b.scene(panne=True); r = b.ask("verify"); need("inaccessible" in r["reason"] and b.store.fails(U) == 0, r)
        b.scene(v=(-V).tolist()); r = b.ask("verify"); need("non reconnu" in r["reason"] and b.store.fails(U) == 1 and b.etat() == "echec", r); b.scene(cotes=1); r = b.ask("verify"); need("réel non confirmé" in r["reason"] and b.store.fails(U) == 2, r)
        b.scene(v=(-V).tolist()); [b.ask("verify") for _ in range(3)]; b.scene(); r = b.ask("verify"); need("verrouillé" in r["reason"] and b.etat() == "bloque", r)
        for c in d.ADMIN: need("root" in b.ask(c)["reason"], c)
        need("refusé" in b.ask("verify", uid=U + 1)["reason"], "autre compte")
def interruptions():
    with Banc() as b:
        b.scene(vide=True); r = [None]; th = threading.Thread(target=lambda: r.__setitem__(0, b.ask("verify"))); th.start(); need(b.allumee(), "camera eteinte"); t = time.monotonic(); need(b.ask("cancel")["ok"], "cancel"); th.join(); need(time.monotonic() - t < .5 and "interrompue" in r[0]["reason"] and b.etat() == "annule", r)
        time.sleep(.2); need(not b.camera(), "camera apres arret")
        s = socket.socket(socket.AF_UNIX); s.connect(str(b.p / "run/socket")); s.sendall(json.dumps(dict(cmd="verify", uid=U)).encode() + b"\n"); need(b.allumee(), "camera"); s.close(); time.sleep(.5); need(not b.camera() and b.store.fails(U) == 0, "client parti")
        b.moteur.send_signal(signal.SIGKILL); b.moteur.wait(); r = b.procs; b.moteur = b.run([sys.executable, "-c", FAUX], dict(PATH=os.environ["PATH"], RUNTIME_DIRECTORY=str(b.p / "mot"), SERVICE_COMPTE=ME)); b.scene(); r = b.ask("verify"); need(r["ok"], ("moteur relance", r))
        b.scene(vide=True); th = threading.Thread(target=lambda: r.update(b.ask("verify"))); th.start(); need(b.allumee(), "camera"); b.moteur.kill(); th.join(); need(not r["ok"] and "interrompu" in r["reason"] and b.store.fails(U) == 0, r)
def demandes():
    with Banc() as b:
        for x in (b"\n", b"[]\n", b"5\n", b"oui\n", b"\xff\n", b"[" * 60000 + b"\n", b'{"cmd":"status"}\n', b'{"cmd":"status","uid":1e3}\n', b'{"cmd":"status","uid":99999999999999999999}\n', b"a" * 300000 + b"\n", b'{"cmd":"status","uid":%d}\n{"cmd":"x"}' % U):
            r = b.raw(x); need(r is None or not r["ok"], (x[:40], r))
        t = time.monotonic(); need(b.raw(b'{"cmd":')["reason"] == "requête invalide" and time.monotonic() - t < 4, "client lent")
        b.ask("verify\n'faux=1", uid=U); S = [socket.socket(socket.AF_UNIX) for _ in range(40)]; [s.connect(str(b.p / "run/socket")) for s in S]; time.sleep(.2); need(b.raw(json.dumps(dict(cmd="status", uid=U)).encode() + b"\n") is None, "trop de clients"); [s.close() for s in S]; time.sleep(.2); need(b.ask("status")["ok"], "places rendues")
        need(all(l.startswith(("cmd=", "prêt")) for l in b.journal().splitlines()), b.journal()); need(b.service.poll() is None, "service arrete")
def hostile():
    ok = dict(consigne="", cadre=None, visage=dict(v=V.tolist(), lacet=0.0, yeux=[.2, .2], haut=8.0, pupille=.5, cotes=.4, sature=0.0, contraste=20.0)); bad = lambda **k: json.dumps(ok | dict(visage=ok["visage"] | k)).encode() + b"\n"
    for n, x in {"illisible": b"\xff\n", "liste": b"[]\n", "sans champ": b"{}\n", "vecteur long": bad(v=(V * 3).tolist()), "vecteur court": bad(v=[1.0]), "vecteur nul": bad(v=[0.0] * 128), "NaN": bad(pupille=float("nan")), "immense": bad(v=[1e308] * 128), "texte": bad(lacet="0"), "sans fin": b"a" * 200000, "raccroche": b"", "ok force": b'{"ok":true}\n', "fin inconnue": b'{"fin":"x"}\n'}.items():
        with Banc(faux=lambda c, x=x: c.sendall(x)) as b: r = b.ask("verify"); need(not r["ok"] and b.store.fails(U) == 0 and "secret" not in r, (n, r)); need(b.service.poll() is None and b.ask("status")["ok"], n)
    # le moteur ne recoit que la duree
    got = []
    with Banc() as b: b.procs[0].kill(); b.procs[0].wait(); (b.p / "mot/socket").unlink(missing_ok=True); s = socket.socket(socket.AF_UNIX); s.bind(str(b.p / "mot/socket")); s.listen(1); th = threading.Thread(target=lambda: b.ask("verify")); th.start(); c, _ = s.accept(); time.sleep(.2); got = c.recv(9999); c.close(); th.join(); need(json.loads(got) == {"secondes": 3}, got)
def muet():
    with Banc(faux=lambda c: time.sleep(11)) as b: t = time.monotonic(); r = b.ask("verify"); need("ne répond plus" in r["reason"] and time.monotonic() - t < 10 and b.store.fails(U) == 0, r)
def absent():
    with Banc(moteur=False) as b: t = time.monotonic(); r = b.ask("verify"); need("indisponible" in r["reason"] and time.monotonic() - t < 14 and b.store.fails(U) == 0, r)
def comptes():
    with Banc(env=dict(MOTEUR_COMPTE="root")) as b: r = b.ask("verify"); need("non reconnu" in r["reason"] and b.store.fails(U) == 0, r)
    with Banc(menv=dict(SERVICE_COMPTE="root")) as b: r = b.ask("verify"); need(not r["ok"] and not b.camera(), r); need("client refuse" in b.journal(), b.journal())
def demarrage():
    for k in ("cle", "etat"):
        with Banc() as b:
            b.service.kill(); b.service.wait(); (b.p / "cle/facelogin-key").write_bytes(b"x" * 31); p = b.run([BIN], dict(RUNTIME_DIRECTORY=str(b.p / "run"), STATE_DIRECTORY=str(b.p / "etat"), CREDENTIALS_DIRECTORY=str(b.p / "cle"))); need(p.wait(3) != 0, "cle invalide")
with cf.ThreadPoolExecutor() as ex:
    F = {f.__name__: ex.submit(f) for f in (normal, interruptions, demandes, hostile, muet, absent, comptes, demarrage)}; bad = 0
    for n, f in F.items():
        try: f.result(); print(f"  ok     {n}")
        except Exception as e: bad += 1; print(f"  ECHEC  {n} : {type(e).__name__} {str(e)[:600]}")
print("service reel :", "OK" if not bad else f"{bad} echec(s)"); sys.stdout.flush(); os._exit(bool(bad))
