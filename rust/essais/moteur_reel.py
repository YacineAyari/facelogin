"""Essaie le vrai moteur Rust : images extremes, demandes invalides, extinction de la camera, chaine complete avec le service.
Utilise la camera quelques secondes, sans rien enregistrer. usage : moteur_reel.py MOTEUR OUTIL SERVICE RACINE"""
import json, os, pwd, socket, struct, subprocess, sys, tempfile, time
from pathlib import Path
R = Path(__file__).resolve().parents[2]; sys.path[:0] = [str(R / "reference/src"), str(R / "reference/service")]; sys.dont_write_bytecode = True
import numpy as np, facelogin as fl, facelogind as d
MOT, OUT, SRV, ROOT = (str(Path(a).resolve()) for a in sys.argv[1:5]); ME, U = pwd.getpwuid(os.getuid()).pw_name, os.getuid(); rng = np.random.default_rng(); bad = 0
def ok(c, what): global bad; bad += not c; print("  ok    " if c else "  ECHEC ", what)
eng = fl.Engine(); p = subprocess.Popen([OUT, ROOT + "/models", "4"], stdin=subprocess.PIPE, stdout=subprocess.PIPE); same = True
yy, xx = np.mgrid[:480, :640]
for g in [np.zeros((360, 400)), np.full((360, 400), 255), rng.integers(0, 256, (360, 400)), rng.integers(0, 256, (480, 640)), rng.integers(0, 2, (361, 403)) * 255, (yy + xx) % 256, np.full((32, 32), 90), rng.integers(0, 256, (33, 47)), rng.integers(80, 90, (720, 1280))]:
    g = np.ascontiguousarray(g).astype(np.uint8); p.stdin.write(b"A" + struct.pack("<II", g.shape[1], g.shape[0]) + g.tobytes()); p.stdin.flush(); l = p.stdout.readline()
    n, o = eng.analyse(g); r = json.loads(l)["vu"] if l else {}; same &= bool(l) and r["consigne"] == eng.hint and (r["visage"] is None) == (o is None)
ok(same and p.poll() is None, "images extremes : meme reponse que l'ancien moteur"); p.kill()
busy = lambda q: any("/dev/video" in os.readlink(f"/proc/{q.pid}/fd/{f}") for f in os.listdir(f"/proc/{q.pid}/fd"))
with tempfile.TemporaryDirectory(prefix="fl") as t:
    t = Path(t); [(t / n).mkdir() for n in ("mot", "run", "etat", "cle", "racine")]; log = open(t / "journal", "w+"); base = dict(PATH=os.environ["PATH"], RUNTIME_DIRECTORY=str(t / "mot"), SERVICE_COMPTE=ME)
    def start(**k): q = subprocess.Popen([MOT], env=base | dict(FACELOGIN_RACINE=ROOT) | k, stdout=log, stderr=log, cwd="/"); [time.sleep(.02) for _ in range(150) if not (t / "mot/socket").exists() and q.poll() is None]; return q
    q = start()
    # le moteur se rend illisible aux autres programmes : on regarde la camera, pas ses fichiers ouverts
    def free():
        try: f = os.open(json.load(open(ROOT + "/camera.json"))["device"], os.O_RDWR | os.O_NONBLOCK)
        except OSError: return None
        import fcntl
        try: fcntl.ioctl(f, 0xC0145608, bytearray(struct.pack("5I", 1, 1, 1, 0, 0))); fcntl.ioctl(f, 0xC0145608, bytearray(struct.pack("5I", 0, 1, 1, 0, 0))); return True
        except OSError: return False
        finally: os.close(f)
    def talk(x, lines=1):
        s = socket.socket(socket.AF_UNIX); s.settimeout(8); s.connect(str(t / "mot/socket")); s.sendall(x); f = s.makefile("rb"); out = []
        try: out = [f.readline() for _ in range(lines)]
        except (ConnectionResetError, TimeoutError): pass
        return s, out
    r = [talk(x)[1] for x in (b"\n", b"{}\n", b"[1]\n", b"\xff\n", b'{"secondes":0}\n', b'{"secondes":181}\n', b'{"secondes":-1}\n', b'{"secondes":1.5}\n', b'{"secondes":"3"}\n', b"a" * 5000 + b"\n")]
    ok(all(x in ([b""], []) for x in r) and q.poll() is None and free(), "demandes invalides : aucune image, camera eteinte")
    a = time.monotonic(); s = socket.socket(socket.AF_UNIX); s.connect(str(t / "mot/socket")); s.sendall(b"{"); s2, x = talk(b'{"secondes":3}\n', 3); ok(len(x) == 3 and all(b"consigne" in l for l in x) and time.monotonic() - a < 6, "client muet : abandonne apres 3 s, le suivant est servi"); s.close()
    on = free(); s2.close(); time.sleep(.3); ok(on is False and free(), "le client part : camera eteinte en moins de 0,3 s")
    s, x = talk(b'{"secondes":1}\n', 40); ok(json.loads([l for l in x if l][-1]) == {"fin": "finie"}, "duree ecoulee : fin annoncee"); s.close()
    # chaine complete
    key = os.urandom(32); (t / "cle/facelogin-key").write_bytes(key); st = d.Store(t / "etat", key); v = rng.normal(size=128); v /= np.linalg.norm(v); st.save(U, dict(v=np.repeat(v[None], 40, 0).astype(np.float32), yaw=0.0))
    z = subprocess.Popen([SRV], env=dict(PATH=os.environ["PATH"], RUNTIME_DIRECTORY=str(t / "run"), STATE_DIRECTORY=str(t / "etat"), CREDENTIALS_DIRECTORY=str(t / "cle"), MOTEUR_SOCKET=str(t / "mot/socket"), MOTEUR_COMPTE=ME), stdout=log, stderr=log); time.sleep(.3)
    def verify(): s = socket.socket(socket.AF_UNIX); s.settimeout(20); s.connect(str(t / "run/socket")); s.sendall(json.dumps(dict(cmd="verify", uid=U)).encode() + b"\n"); return json.loads(s.makefile("rb").readline())
    r = verify(); ok(not r["ok"] and r["reason"] in ("visage non reconnu", "aucun visage détecté", "regardez l'écran avec les deux yeux"), f"service et moteur Rust ensemble, visage inconnu refuse : {r['reason']}")
    q.kill(); q.wait(); q = start(SERVICE_COMPTE="root"); r = verify(); ok(not r["ok"] and free(), f"compte non autorise : {r['reason']}"); q.kill(); q.wait()
    (t / "racine/models").mkdir()
    for n in ("detection", "reconnaissance", "points"): b = Path(ROOT, f"models/{n}.flm").read_bytes(); (t / f"racine/models/{n}.flm").write_bytes(b[:-4] if n == "points" else b)
    (t / "mot/socket").unlink(missing_ok=True); q = start(FACELOGIN_RACINE=str(t / "racine")); ok(q.wait(5) != 0, "modele tronque : refuse de demarrer")
    z.kill(); z.wait(); log.seek(0); j = log.read(); ok("panicked" not in j, "aucun arret brutal"); "-v" in sys.argv and print(j)
print("moteur reel :", "OK" if not bad else f"{bad} echec(s)"); sys.exit(bool(bad))
