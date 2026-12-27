"""Tests sans root ni camera."""
import os, sys, tempfile
from pathlib import Path
sys.path.insert(0, str(Path(__file__).parent))
import numpy as np, facelogind as d
def refused(f, *a):
    try: f(*a)
    except d.Refused as e: return str(e)
    raise AssertionError("aurait du etre refuse")
with tempfile.TemporaryDirectory() as t:
    k = os.urandom(32); s = d.Store(t, k)
    v = np.random.default_rng(0).normal(size=(40, 128)); v /= np.linalg.norm(v, axis=1)[:, None]
    imp = dict(cmd="import", uid=1000, v=v.tolist(), yaw=0.0)
    H = lambda r, peer: d.handle(r, peer, s, None)
    for c in d.ADMIN: refused(H, dict(cmd=c, uid=1000), 1000)
    refused(H, dict(cmd="verify", uid=1000), 1001); refused(H, dict(cmd="status", uid=1000), 1001)
    for u in (True, "1000", -1, 0, None, 1.0): refused(H, dict(cmd="status", uid=u), 0)
    assert "aucun visage" in refused(H, dict(cmd="verify", uid=1000), 1000)
    assert H(imp, 0)["ok"]; assert np.allclose(s.load(1000)["v"], v, atol=1e-6)
    refused(H, {**imp, "v": [[1.0]]}, 0); refused(H, {**imp, "v": "x"}, 0); refused(H, {**imp, "v": (v * 2).tolist()}, 0)
    f = Path(t, "1000.face"); raw = f.read_bytes()
    assert f.stat().st_mode & 0o777 == 0o600 and v[0].astype("f4").tobytes() not in raw
    Path(t, "1001.face").write_bytes(raw); refused(s.load, 1001)          # fichier d'un autre uid
    f.write_bytes(raw[:-1] + bytes([raw[-1] ^ 1])); refused(s.load, 1000)  # fichier modifie
    f.write_bytes(raw); refused(d.Store(t, os.urandom(32)).load, 1000)     # mauvaise cle
    real = d.recognise; out = [None]; d.recognise = lambda *a: out[0]
    V = lambda: H(dict(cmd="verify", uid=1000), 1000)
    out[0] = dict(ok=False, seen=0, known=0, unknown=0, scores=[.5], stopped=False, blocked=False, flat=0, relief=[]); [V() for _ in range(8)]; assert s.fails(1000) == 0
    out[0] = dict(ok=False, seen=30, known=0, unknown=30, scores=[.5], stopped=False, blocked=False, flat=0, relief=[]); [V() for _ in range(5)]; assert "verrouillé" in refused(V)
    out[0] = dict(ok=True, seen=6, known=6, unknown=0, scores=[.5], stopped=False, blocked=False, flat=0, relief=[]); refused(V); H(dict(cmd="reset", uid=1000), 0); assert V()["ok"] and s.fails(1000) == 0
    out[0] = dict(ok=False, seen=30, known=0, unknown=30, scores=[.5], stopped=False, blocked=False, flat=0, relief=[]); assert "score_max" not in V()
    out[0] = dict(ok=False, seen=30, known=30, unknown=0, scores=[.5], stopped=False, blocked=False, flat=0, relief=[]); [V() for _ in range(8)]; assert s.fails(1000) == 1 and "deux yeux" in V()["reason"]
    out[0] = dict(ok=True, seen=6, known=6, unknown=0, scores=[.5], stopped=False, blocked=False, flat=0, relief=[]); L = lambda: H(dict(cmd="login", uid=1000), 0); P = lambda x: H(dict(cmd="store", uid=1000, secret=x), 0)
    H(dict(cmd="reset", uid=1000), 0); refused(L); refused(P, "x"); H(dict(cmd="login-on", uid=1000), 0); assert "mémorisé" in refused(L)
    for bad in ("", None, 5, "a\0b", "x" * 1025): refused(P, bad)
    P("pâsse"); assert L()["secret"] == "pâsse" and "pâsse".encode() not in Path(t, "1000.secret").read_bytes()
    assert "secret" not in V() and H(dict(cmd="status", uid=1000), 1000)["secret"] is True
    out[0] = dict(ok=False, seen=30, known=0, unknown=30, scores=[.5], stopped=False, blocked=False, flat=0, relief=[]); assert "secret" not in L(); H(dict(cmd="login-off", uid=1000), 0); assert not Path(t, "1000.secret").exists()
    H(dict(cmd="delete", uid=1000), 0); assert not f.exists()
    # --- recherche longue, avec une fausse camera a 100 images/s
    import json, socket, threading, time, contextlib
    me = os.getuid(); assert me != 0
    d.recognise = real; H(imp, 0); yaw = 0.0
    face = lambda i, yaw=0.0, eyes=.2, pupil=.5, edge=.4: dict(pupil=pupil, edge=edge, v=(v[0] if i else -v[0]), yaw=yaw, gaze=dict(open=[eyes, eyes]))
    import types; Real = d.fl.Camera; d.fl.Camera = lambda: contextlib.nullcontext(types.SimpleNamespace(blocked=False, stop=None)); feed = [None]
    def observe(cam, eng, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end: time.sleep(.01); yield 1, feed[0]
    d.fl.observe = observe; d.fl.similarity = lambda p, x: float(x @ v[0]); E = type("E", (), dict(hint=""))
    states = []; d.publish = lambda s_, u=0: states.append(s_)
    def go(peer=0, wait=60, uid=1000, change=()):
        for dt, f in change: threading.Timer(dt, f).start()
        t0 = time.monotonic(); r = d.handle(dict(cmd="verify", uid=uid, wait=wait), peer, s, E); return r, time.monotonic() - t0
    setf = lambda x: (lambda: feed.__setitem__(0, x))
    feed[0] = None; r, dt = go(change=[(.5, setf(face(1)))]); assert r["ok"] and .5 < dt < 1, (r, dt)
    feed[0] = None; r, dt = go(change=[(.3, lambda: d.handle(dict(cmd="cancel", uid=1000), 1000, s, E))]); assert "interrompue" in r["reason"] and dt < .6 and s.fails(1000) == 0
    assert states[-1] == "annule"
    feed[0] = None; r, dt = go(change=[(.2, lambda: d.handle(dict(cmd="cancel", uid=1001), 1001, s, E)), (.6, setf(face(1)))]); assert r["ok"], r    # un autre compte n'interrompt pas la recherche
    # chaque compte regle son verrouillage
    K = lambda c, peer, uid=1000, **q: d.handle(dict(cmd=c, uid=uid, **q), peer, s, E)
    refused(K, "lock-off", 1001); refused(K, "lock-on", 1000); assert K("status", 1000)["lock"] and K("lock-off", 1000)["ok"] and not K("status", 1000)["lock"]
    assert "désactivé" in refused(lambda: K("verify", 0, lock=True)) and K("status", 0, 1001)["lock"]; assert K("verify", 1000)["ok"]; K("lock-on", 0); assert K("verify", 0, lock=True)["ok"]
    # numero de compte reattribue : l'ancien visage et l'ancien mot de passe sont effaces
    nom = d.account; H(dict(cmd="login-on", uid=1000), 0); H(dict(cmd="store", uid=1000, secret="x"), 0); d.account = lambda u: "nouveau"
    q = K("status", 1000); assert not (q["enrolled"] or q["login"] or q["secret"]) and not list(Path(t).glob("1000.*")); d.account = nom; H(imp, 0)
    refused(d.handle, dict(cmd="cancel", uid=1000), 4242, s, E); vrai = d.account; d.account = lambda u: {60578: "gdm-greeter", 60579: "gdm-greeter-2", 120: "gdm", 1005: "gdm-greeterx"}.get(u, vrai(u))
    for g in (60578, 60579, 120): d.handle(dict(cmd="cancel", uid=1000), g, s, E); refused(d.handle, dict(cmd="status", uid=1000), g, s, E)
    refused(d.handle, dict(cmd="cancel", uid=1000), 1005, s, E); d.account = vrai
    feed[0] = face(0); r, dt = go(); assert "non reconnu" in r["reason"] and dt < 1 and s.fails(1000) == 1                      # inconnu : refus rapide, compte
    r, dt = go(change=[(.1, d.SCAN.cancel)]); assert s.fails(1000) == 2                                                         # interrompre ne masque pas l'echec
    d.handle(dict(cmd="reset", uid=1000), 0, s, E); states.clear()
    for n, (p, e) in enumerate(((.24, .99), (.5, .99), (.24, .4)), 1):                                                       # photo ressemblante : un seul indice suffit a refuser
        feed[0] = face(1, pupil=p, edge=e); r, dt = go(); assert not r["ok"] and "réel non confirmé" in r["reason"] and dt < 1 and s.fails(1000) == n, r
    assert states[-1] == "echec" and "ok" not in states; d.handle(dict(cmd="reset", uid=1000), 0, s, E)
    feed[0] = face(1, pupil=.24); r, dt = go(change=[(.1, setf(face(1)))]); assert r["ok"] and s.fails(1000) == 0, r            # vrai visage mal vu au debut : accepte ensuite
    states.clear(); feed[0] = face(1, eyes=.05); r, dt = go(change=[(.4, setf(face(1)))]); assert r["ok"] and states == ["recherche", "regard", "recherche", "ok"], states
    feed[0] = None; r, dt = go(peer=1000, wait=60); assert 2.9 < dt < 3.5                                                       # un simple utilisateur reste limite a 3 s
    old = []; th = threading.Thread(target=lambda: old.append(go())); th.start(); time.sleep(.2); feed[0] = face(1); feed[0] = None
    r, dt = go(change=[(.3, setf(face(1)))]); th.join(2); assert r["ok"] and "interrompue" in old[0][0]["reason"]                 # la nouvelle demande remplace l'ancienne
    d.peer_uid = lambda c: 0; feed[0] = None; a, b = socket.socketpair(); th = threading.Thread(target=d.serve, args=(b, s, E)); th.start()
    a.sendall(b'{"cmd":"verify","uid":1000,"wait":60}\n'); time.sleep(.3); assert th.is_alive(); a.close(); th.join(1); assert not th.is_alive()   # client parti : camera liberee
    # --- enregistrement et amelioration guides
    d.SETTLE = .05; G = type("G", (), dict(hint="", box=(.5, .5, .4))); msgs = []
    P = dict(face=(0, 8), gauche=(.2, 8), droite=(-.2, 8), haut=(0, 24), bas=(0, -8), bouge=(.1, 8)); who = [v[0]]; relief = [.5, .4]
    def guided(cam, eng, seconds):
        for _ in range(60):
            time.sleep(.005); p = next(m["pose"] for m in reversed([dict(pose=q) for q in cur])); y, z = P[p]
            yield 1, dict(pupil=relief[0], edge=relief[1], v=who[0], yaw=y, pitch=.5, sat=0, contrast=20, gaze=dict(open=[.2, .2], up=z))
    cur = ["face"]; names = {t: n for n, t in d.fl.POSES}; names |= {"Regardez l'écran normalement": "face", "Bougez doucement la tête en regardant l'écran": "bouge"}
    def say(m):
        msgs.append(m)
        if isinstance(m, str) and m in names: cur.append(names[m])
    oldobs, d.fl.observe = d.fl.observe, guided; sim, d.fl.similarity = d.fl.similarity, lambda p, x: float(np.sort(p["v"] @ x)[-3:].mean())
    assert d.handle(dict(cmd="enroll", uid=1000), 0, s, G, say)["ok"]; pr = s.load(1000); assert pr["v"].shape == (40, 128) and int(pr["base"]) == 40
    L = [m["live"] for m in msgs if isinstance(m, dict)]; assert [l["n"] for l in L if l["got"] == 8] == [0, 1, 2, 3, 4]
    assert max(l["turn"] for l in L if l["pose"] == "gauche") > .1 > -.1 > min(l["turn"] for l in L if l["pose"] == "droite") and L[-1]["nod"] < 0 and all(set(l) == {"pose", "n", "total", "got", "need", "hint", "box", "turn", "nod"} for l in L)
    s.set_fails(1000, 2); assert d.handle(dict(cmd="improve", uid=1000), 0, s, G, say)["ok"] and len(s.load(1000)["v"]) == 56 and s.fails(1000) == 2
    for _ in range(6): d.handle(dict(cmd="improve", uid=1000), 0, s, G, say)
    assert s.load(1000)["v"].shape[0] == d.MAX_VECTORS and np.allclose(s.load(1000)["v"][:40], pr["v"], atol=1e-6)
    before = Path(t, "1000.face").read_bytes(); who[0] = v[1] - v[0] * (v[1] @ v[0]); who[0] /= np.linalg.norm(who[0])
    assert "non captée" in refused(d.handle, dict(cmd="improve", uid=1000), 0, s, G, say); who[0] = v[0]                          # autre personne : refus
    threading.Timer(.1, d.SCAN.cancel).start(); assert "interrompu" in refused(d.handle, dict(cmd="enroll", uid=1000), 0, s, G, say)
    assert Path(t, "1000.face").read_bytes() == before                                                                       # rien n'est modifie
    for up, want in ((45, "un peu moins"), (10, "encore un peu"), (-10, "autre sens")):                                      # menton trop leve, pas assez, a l'envers
        P["haut"] = (0, up); msgs.clear(); cur.append("face"); assert "non captée" in refused(d.handle, dict(cmd="enroll", uid=1000), 0, s, G, say); assert any(want in m["live"]["hint"] for m in msgs if isinstance(m, dict)), want
    P["haut"] = (0, 24); assert d.pose_hint("haut", 0, 15, .2) and not d.pose_hint("haut", 0, 15, .7) and Path(t, "1000.face").read_bytes() == before
    for relief[:] in ([.24, .99], [.5, .99], [.24, .4]):                                                                      # une photo n'entre jamais dans le profil
        for c in ("enroll", "improve"): assert "réel non confirmé" in refused(d.handle, dict(cmd=c, uid=1000), 0, s, G, say)
    relief[:] = [.5, .4]; assert Path(t, "1000.face").read_bytes() == before
    # ancien profil sans champ "base"
    assert len(d.improve(G, dict(v=pr["v"], yaw=0.0), say)["v"]) == 56
    d.fl.observe, d.fl.similarity = oldobs, sim
    # consigne de cadrage pendant la recherche
    d.handle(dict(cmd="reset", uid=1000), 0, s, E); states.clear(); feed[0] = None; E.hint = "inclinez l'écran vers le bas ou remontez-vous"
    r, dt = go(change=[(.4, setf(face(1)))]); assert r["ok"] and states == ["recherche", "cadre_bas", "recherche", "ok"], states
    feed[0] = None; r, dt = go(peer=1000); assert "vers le bas" in r["reason"] and s.fails(1000) == 0; E.hint = ""
    # camera masquee
    F = d.fl; rng = np.random.default_rng(1); shut = [False]; F.shutter_closed = lambda *a: shut[0]; F.cv2.VideoCapture = None
    scene = np.clip(np.kron(rng.integers(0, 90, (36, 40)), np.ones((10, 10))), 0, 255).astype(np.uint8)
    yy, xx = np.mgrid[0:F.H, 0:F.W]; doigt = np.clip(200 - np.hypot(yy - 180, xx - 200) * .5 + rng.normal(0, 2, yy.shape), 0, 255).astype(np.uint8)
    faible = np.clip(rng.normal(3, 1.5, yy.shape), 0, 255).astype(np.uint8); noir = np.zeros_like(scene)
    def cam(img, close_at=None):
        c, n = Real(), [0]
        def read():
            time.sleep(.005); n[0] += 1; shut[0] = close_at is not None and n[0] >= close_at
            return True, img if n[0] % 2 else noir
        c.cap = types.SimpleNamespace(read=read); t0 = time.monotonic(); k = len(list(c.lit(.6))); return c.blocked, k, time.monotonic() - t0
    assert not cam(scene)[0] and cam(scene)[1] > 20
    for img in (doigt, faible, noir): b, k, dt = cam(img); assert b and dt < .3, (b, k, dt)
    # plein jour : l'image ambiante est retiree et jamais analysee ; camera sans alternance : images intactes
    def jour(images):
        c, n = Real(), [0]
        def read(): time.sleep(.003); n[0] += 1; return True, images(n[0])
        c.cap = types.SimpleNamespace(read=read); g = list(c.lit(.4)); return c.blocked, g[2:], n[0]
    clair = np.clip(np.kron(rng.integers(20, 120, (36, 40)), np.ones((10, 10))), 0, 255).astype(np.uint8); plein = F.cv2.add(clair, scene)
    for debut in (0, 1): b, g, n = jour(lambda n: plein if (n + debut) % 2 else clair); assert not b and len(g) > .4 * n and all((x == scene).all() for x in g), (b, len(g), n)
    b, g, n = jour(lambda n: plein if (n + n // 15) % 2 else clair); assert not b and len(g) > .3 * n and all((x == scene).all() for x in g), (b, len(g), n)   # images perdues
    b, g, n = jour(lambda n: scene); assert not b and len(g) > .9 * n and all((x == scene).all() for x in g)
    b, g, n = jour(lambda n: F.cv2.add(scene, n % 40)); assert not b and len(g) > .9 * n, (b, len(g), n)                     # luminosite qui varie sans alterner
    # clapet : indicateur perime a l'allumage, indicateur faux, vraie fermeture en cours de route
    def clapet(images, indicateur):
        c, n = Real(), [0]
        def read(): time.sleep(.005); n[0] += 1; return True, images(n[0])
        F.shutter_closed = lambda *a: indicateur(n[0]); c.cap = types.SimpleNamespace(read=read); k = len(list(c.lit(.5))); return c.blocked, k, n[0]
    alt = lambda img: (lambda n: img if n % 2 else noir)
    b, k, n = clapet(alt(scene), lambda n: n <= 2); assert not b and k > 15, (b, k, n)                          # rouvert, valeur perimee
    b, k, n = clapet(alt(scene), lambda n: True); assert not b and k > 15, (b, k, n)                            # indicateur bloque a tort
    b, k, n = clapet(alt(noir), lambda n: True); assert b and n <= 4, (b, k, n)                                  # vraiment ferme
    b, k, n = clapet(lambda n: scene if n % 2 and n < 20 else noir, lambda n: n >= 20); assert b and n <= 24, (b, k, n)  # ferme pendant la recherche
    F.shutter_closed = lambda *a: shut[0]; shut[0] = False
    c = Real(); c.cap = types.SimpleNamespace(read=lambda: (time.sleep(.005), (True, scene))[1]); t0 = time.monotonic(); c.stop = lambda: time.monotonic() - t0 > .2
    list(c.lit(60)); assert time.monotonic() - t0 < .4 and not c.blocked
    d.handle(dict(cmd="reset", uid=1000), 0, s, E); 
    class Fausse:
        isOpened = lambda self: True
        set = release = lambda self, *a: None
        def read(self): time.sleep(.005); return True, noir
    F.cv2.VideoCapture = lambda *a: Fausse(); F.camera.select = lambda root: dict(device="", width=F.W, height=F.H); F.Camera = Real; F.observe = lambda cam, eng, n: ((0, None) for _ in cam.lit(n)); shut[0] = True
    r, dt = go(); assert "masquée" in r["reason"] and dt < .1 and s.fails(1000) == 0 and states[-1] == "cache"
# client : plusieurs captures pour une seule autorisation, et rien d'autre
import importlib.machinery as im, importlib.util as iu, io as _io
sys.dont_write_bytecode = True; l = im.SourceFileLoader("ctl", str(Path(__file__).parent / "facelogin-ctl")); c = iu.module_from_spec(iu.spec_from_loader("ctl", l)); l.exec_module(c)
for lines, want in ((b"ameliorer\nameliorer\n", ["enroll", "improve", "improve"]), (b"supprimer\nameliorer\n", ["enroll"]), (b"", ["enroll"])):
    done = []; c.call = lambda q, live=False: (done.append(q["cmd"]), dict(ok=True))[1]; r, w = os.pipe(); os.write(w, lines); os.close(w); old, sys.stdin = sys.stdin, os.fdopen(r)
    try: c.guided("enregistrer", 1000)
    except SystemExit as e: assert e.code == 0
    sys.stdin = old; assert done == want, done
# choix de la camera
K = d.fl.camera; cam = lambda dev, name, fm, sz: dict(device=dev, name=name, formats=fm, sizes=sz)
R = K.candidates([None, cam("a", "HP 5MP", ["MJPG", "YUYV"], []), cam("b", "RGB", ["YUYV", "GREY"], [(640, 480)]), cam("c", "Capteur", ["GREY"], [(640, 480)]), cam("e", "Vide", ["GREY"], []), cam("f", "X IR Camera", ["GREY"], [(1280, 720), (640, 360), (160, 120)])])
assert [(c["device"], c["width"], c["height"]) for c in R] == [("f", 640, 360), ("c", 640, 480)], R
assert K.pick([(200, 200), (160, 120)]) == (200, 200) and K.pick([]) is None
print("tests du service : OK")
