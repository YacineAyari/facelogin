#!/usr/bin/env python3
"""Service de reconnaissance faciale. Repond oui ou non sur une socket locale.

- La cle AES vient de systemd (LoadCredentialEncrypted, scellee par le TPM).
- Les vecteurs du visage sont chiffres sur disque (AES-256-GCM), un fichier par uid.
- Seul root peut enregistrer, importer, supprimer, reinitialiser ou voir les scores.
"""
import contextlib, io, json, os, pwd, re, select, socket, statistics as st, struct, sys, threading, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))
import numpy as np
from cryptography.exceptions import InvalidTag
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
import facelogin as fl

MAX_FAILS = 5
MAX_WAIT = 60        # duree maximale d'une recherche, en secondes
FLAT_FRAMES = 6      # images sans relief a partir desquelles l'essai compte comme un echec
FLAT = "visage réel non confirmé : dégagez vos yeux, évitez les reflets"
UNKNOWN_FRAMES = 22  # environ 3 s d'un visage inconnu de face
MAX_CLIENTS = 16
MAX_REQUEST = 256 * 1024
MAX_VECTORS = 120    # au-dela, les ajouts les plus anciens sont remplaces ; l'enregistrement initial est garde
# Consignes de cadrage affichables pendant une recherche.
FRAMING = {"inclinez l'écran vers le bas ou remontez-vous": "cadre_bas", "inclinez l'écran vers le haut ou baissez-vous": "cadre_haut",
           "recentrez-vous": "cadre_centre", "approchez-vous": "cadre_pres"}
ADMIN = {"enroll", "improve", "import", "delete", "reset", "test", "login", "store", "login-on", "login-off", "lock-on"}


class Refused(Exception):
    pass


def account(uid):
    try:
        return pwd.getpwuid(uid).pw_name
    except KeyError:
        return ""


def greeter(uid):
    """L'ecran de connexion peut seulement interrompre une recherche. GDM 50 cree son utilisateur a la volee."""
    return uid != 0 and re.fullmatch(r"gdm|gdm-greeter(-\d+)?", account(uid)) is not None


class Store:
    def __init__(self, state, key):
        if len(key) != 32:
            sys.exit("Clé invalide")
        self.dir, self.aes = Path(state), AESGCM(key)

    def _path(self, uid, ext):
        return self.dir / f"{uid}.{ext}"

    def _write(self, path, data):
        tmp = path.with_suffix(path.suffix + ".tmp")
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "wb") as fh:
            fh.write(data)
            fh.flush()
            os.fsync(fh.fileno())
        os.replace(tmp, path)

    def save(self, uid, prof):
        v = np.asarray(prof["v"], np.float32)
        if v.ndim != 2 or v.shape[1] != 128 or not 8 <= len(v) <= 200 or not np.isfinite(v).all() \
                or not np.allclose(np.linalg.norm(v, axis=1), 1, atol=1e-3):
            raise Refused("profil invalide")
        buf, nonce = io.BytesIO(), os.urandom(12)
        np.savez(buf, v=v, yaw=float(prof["yaw"]), base=int(prof.get("base", len(v))), name=account(uid))
        self._write(self._path(uid, "face"), nonce + self.aes.encrypt(nonce, buf.getvalue(), b"facelogin-v1:%d" % uid))

    def drop_foreign(self, uid):
        """Efface les donnees d'un ancien compte dont le numero a ete reattribue a un autre."""
        try:
            prof = self.load(uid)
        except Refused:
            return
        if "name" not in prof:  # profil d'une version anterieure
            self.save(uid, prof)
        elif str(prof["name"]) != account(uid):
            self.delete(uid)
            print(f"uid={uid} : données d'un ancien compte effacées", flush=True)

    # Visage au verrouillage, reglable par chaque compte ; actif par defaut.
    def lock_enabled(self, uid):
        return not self._path(uid, "nolock").exists()

    def set_lock(self, uid, on):
        if on:
            self._path(uid, "nolock").unlink(missing_ok=True)
        else:
            self._write(self._path(uid, "nolock"), b"1")

    def load(self, uid):
        try:
            raw = self._path(uid, "face").read_bytes()
        except FileNotFoundError:
            raise Refused("aucun visage enregistré")
        try:
            clear = self.aes.decrypt(raw[:12], raw[12:], b"facelogin-v1:%d" % uid)
        except InvalidTag:
            raise Refused("données illisibles : clé changée ou fichier modifié")
        with np.load(io.BytesIO(clear), allow_pickle=False) as d:
            return {k: d[k] for k in d.files}

    # Mot de passe de session, garde seulement si la connexion par visage est activee.
    def login_enabled(self, uid):
        return self._path(uid, "login").exists()

    def set_login(self, uid, on):
        if on:
            self._write(self._path(uid, "login"), b"1")
        else:
            for ext in ("secret", "login"):
                self._path(uid, ext).unlink(missing_ok=True)

    def save_secret(self, uid, secret):
        if not self.login_enabled(uid):
            raise Refused("connexion par visage désactivée")
        if not isinstance(secret, str) or not 0 < len(secret.encode()) <= 1024 or "\0" in secret:
            raise Refused("mot de passe invalide")
        nonce = os.urandom(12)
        self._write(self._path(uid, "secret"), nonce + self.aes.encrypt(nonce, secret.encode(), b"facelogin-secret-v1:%d" % uid))

    def load_secret(self, uid):
        if not self.login_enabled(uid):
            raise Refused("connexion par visage désactivée")
        try:
            raw = self._path(uid, "secret").read_bytes()
            return self.aes.decrypt(raw[:12], raw[12:], b"facelogin-secret-v1:%d" % uid).decode()
        except FileNotFoundError:
            raise Refused("mot de passe pas encore mémorisé")
        except InvalidTag:
            raise Refused("données illisibles : clé changée ou fichier modifié")

    def delete(self, uid):
        for ext in ("face", "fails", "secret", "login", "nolock"):
            self._path(uid, ext).unlink(missing_ok=True)

    def fails(self, uid):
        try:
            return int(self._path(uid, "fails").read_text())
        except FileNotFoundError:
            return 0
        except ValueError:
            return MAX_FAILS

    def set_fails(self, uid, n):
        self._write(self._path(uid, "fails"), str(n).encode())


def recognise(eng, prof, wait=3, stop=lambda: False, live=lambda state: None):
    """Cherche un visage pendant `wait` secondes. S'arrete des que la personne est reconnue et regarde
    l'ecran, qu'un inconnu ou une photo reste face a la camera (~3 s), ou que `stop` le demande."""
    r = dict(ok=False, seen=0, known=0, unknown=0, scores=[], stopped=False, blocked=False, framing="", flat=0, relief=[])
    good, streak = [], 0
    away = same = 0
    shown = prev = None
    with fl.Camera() as cam:
        cam.stop = stop
        for _, o in fl.observe(cam, eng, wait):
            if stop():
                break
            if not o:
                if eng.hint != "surexposé":  # la camera sature sur ses premieres images
                    streak = away = 0
                    state = FRAMING.get(eng.hint, "recherche")
                    same, prev = same + 1 if state == prev else 1, state
                    if same == 6:  # 0,8 s : evite de faire clignoter la consigne
                        shown = state
                        live(state)
                        r["framing"] = eng.hint if state != "recherche" else r["framing"]
                continue
            same, prev = 0, None
            if shown not in (None, "recherche"):
                shown = None
                live("recherche")
            r["seen"] += 1
            s = fl.similarity(prof, o["v"])
            r["scores"] = r["scores"][-199:] + [s]
            if s < fl.T_MATCH:
                streak = 0
                r["unknown"] += abs(o["yaw"] - float(prof["yaw"])) < fl.T_FRONT
                if r["unknown"] >= UNKNOWN_FRAMES and r["known"] < fl.N_MATCH:
                    break
                continue
            r["known"] += 1
            if fl.attentive(prof, o):
                streak, away = streak + 1, 0
                live("recherche")
                good = (good + [o] if streak > 1 else [o])[-fl.N_MATCH:]
                r["relief"] = r["relief"][-199:] + [(o["pupil"], o["edge"])]
                if streak >= fl.N_MATCH and not fl.lifelike(good):
                    r["flat"] += 1
                    if r["flat"] >= UNKNOWN_FRAMES:
                        break
                elif streak >= fl.N_MATCH:
                    r["ok"] = True
                    break
            else:
                streak, away = 0, away + 1
                if away == 4:
                    live("regard")
    r["stopped"] = not r["ok"] and stop()
    r["blocked"] = not r["ok"] and cam.blocked
    return r


class Scan:
    """Une seule recherche a la fois ; elle peut etre interrompue depuis une autre connexion."""
    def __init__(self):
        self.lock, self.guard, self.event = threading.Lock(), threading.Lock(), None
        self.owner = None

    def cancel(self, uid=None):
        """Sans uid : toute recherche. Avec uid : seulement celle de ce compte."""
        with self.guard:
            if self.event and uid in (None, self.owner):
                self.event.set()

    @contextlib.contextmanager
    def hold(self, uid):
        if not self.lock.acquire(timeout=3):
            raise Refused("caméra déjà utilisée par une autre recherche")
        with self.guard:
            self.event, self.owner = threading.Event(), uid
        try:
            yield self.event
        finally:
            with self.guard:
                self.event = self.owner = None
            self.lock.release()


SCAN = Scan()


def publish(state, uid=0):
    """Etat public pour l'animation : ni score ni donnee faciale."""
    d = os.environ.get("RUNTIME_DIRECTORY")
    if d:
        tmp = Path(d, ".etat")
        tmp.write_text(json.dumps(dict(etat=state, uid=uid, t=time.time())))
        tmp.chmod(0o644)
        os.replace(tmp, Path(d, "etat"))


FRONT_UP = 8.0  # inclinaison habituelle de face, en degres
SETTLE = 1.5  # temps laisse pour lire la consigne et bouger, camera deja allumee


def pose_hint(name, dy, du, sim):
    """Consigne pour atteindre la pose, ou "". dy : lacet, positif vers la gauche de la personne ; du : degres vers le haut.
    Plages mesurees : au-dela, le visage ne ressemble plus assez a la vue de face (0,13 a +35 degres)."""
    if name == "face":
        return ""
    v, low, high = {"gauche": (dy, .10, .45), "droite": (-dy, .10, .45), "haut": (du, 8, 25), "bas": (-du, 8, 35)}[name]
    return ("dans l'autre sens" if v < -low else "encore un peu" if v < low else
            "un peu moins, revenez vers l'écran" if v > high or sim < 0.5 else "")


def capture(cam, eng, say, stop, step, need, accept, ref):
    """Capte `need` images acceptees par `accept(o)`, qui rend une consigne ou "". Envoie la position du visage en
    direct (jamais d'image) : turn > 0 vers la gauche de la personne, nod > 0 vers le haut."""
    name, text, n, total = step
    say(text)
    got, last, t0 = [], None, time.monotonic()
    for _, o in fl.observe(cam, eng, 20 + SETTLE):
        if stop():
            break
        hint = eng.hint
        ready = time.monotonic() - t0 >= SETTLE
        if o and not hint:
            hint = "lumière trop forte" if o["sat"] > 0.25 else "image trop sombre" if o["contrast"] < 8 else accept(o)
            if ready and not hint:
                got.append(o)
        yaw, up = ref()
        say(dict(live=dict(pose=name, n=n, total=total, got=len(got), need=need, hint=hint if ready else "", box=eng.box,
                           turn=round(o["yaw"] - yaw, 3) if o else None, nod=round(o["gaze"]["up"] - up, 1) if o and o["gaze"] else None)))
        if ready and hint and hint != last:
            say("  " + hint)
        last = hint
        if len(got) == need:
            if name == "face" and not fl.lifelike(got):  # une photo ne doit jamais entrer dans le profil
                raise Refused(FLAT + ", rien n'a été modifié")
            say("  capté")
            return got
    if stop():
        raise Refused("interrompu, rien n'a été modifié")
    if cam.blocked:
        raise Refused("caméra masquée ou clapet fermé, rien n'a été modifié")
    raise Refused("pose non captée, rien n'a été modifié")


def enroll(eng, say, stop=lambda: False):
    kept, front, mean = [], None, None
    ref = lambda: front or (0.0, FRONT_UP)

    def accept(o):
        if not o["gaze"]:
            return "revenez un peu vers l'écran"
        if front is None:
            return ""
        return pose_hint(name, o["yaw"] - front[0], o["gaze"]["up"] - front[1], float(o["v"] @ mean))

    with fl.Camera() as cam:
        cam.stop = stop
        for i, (name, text) in enumerate(fl.POSES):
            got = capture(cam, eng, say, stop, (name, text, i, len(fl.POSES)), 8, accept, ref)
            if name == "face":
                front = st.median(o["yaw"] for o in got), st.median(o["gaze"]["up"] for o in got)
                mean = np.mean([o["v"] for o in got], 0)
            kept += got
    V = np.array([o["v"] for o in kept], np.float32)
    if (V @ V[:8].mean(0)).min() < 0.3:
        raise Refused("captures incohérentes, rien n'a été modifié")
    return dict(v=V, yaw=front[0])


def improve(eng, prof, say, stop=lambda: False):
    """Ajoute des captures a un profil existant. Refuse si ce n'est pas nettement la meme personne : l'autre personne
    testee ne depassait pas 0,37."""
    yaw = float(prof["yaw"])
    accept = lambda o: ("regardez l'écran" if abs(o["yaw"] - yaw) >= fl.T_FRONT + .1 else
                        "visage différent de celui enregistré" if fl.similarity(prof, o["v"]) < 0.42 else "")
    kept = []
    with fl.Camera() as cam:
        cam.stop = stop
        for i, step in enumerate((("face", "Regardez l'écran normalement"), ("bouge", "Bougez doucement la tête en regardant l'écran"))):
            kept += capture(cam, eng, say, stop, (*step, i, 2), 8, accept, lambda: (yaw, FRONT_UP))
    if st.median(fl.similarity(prof, o["v"]) for o in kept) < 0.50:
        raise Refused("trop différent de l'enregistrement : refaites l'enregistrement complet")
    old, new = np.asarray(prof["v"], np.float32), np.array([o["v"] for o in kept], np.float32)
    base = int(prof.get("base", len(old)))
    added = np.concatenate([old[base:], new])[-max(MAX_VECTORS - base, len(new)):]
    return dict(v=np.concatenate([old[:base], added]), yaw=yaw, base=base)


def scan(cmd, uid, peer, wait, store, eng, gone):
    prof = store.load(uid)
    secret = store.load_secret(uid) if cmd == "login" else None
    wait = min(max(wait, 3), MAX_WAIT) if peer == 0 and type(wait) is int else 3
    if peer == 0:
        SCAN.cancel()  # une nouvelle demande de GDM remplace une recherche abandonnee
    with SCAN.hold(uid) as cancelled:
        before = store.fails(uid)
        if cmd != "test":
            if before >= MAX_FAILS:
                publish("bloque", uid)
                raise Refused("verrouillé après trop d'échecs, mot de passe requis")
            # Compte l'echec d'avance : couper la connexion ou le service ne l'evite pas.
            store.set_fails(uid, before + 1)
        last, final = [None], "cache"
        def live(state):
            if state != last[0]:
                last[0] = state
                publish(state, uid)
        live("recherche")
        try:
            r = recognise(eng, prof, wait, lambda: cancelled.is_set() or gone(), live)
            away = not r["ok"] and r["known"] >= fl.N_MATCH
            flat = not r["ok"] and r["flat"] >= FLAT_FRAMES
            if r["relief"]:  # deux moyennes sur tout le visage : utiles au reglage, sans donnee faciale
                print("relief : pupille=%.2f cotes=%.2f images=%d refusees=%d" % (*np.median(r["relief"], 0), len(r["relief"]), r["flat"]), flush=True)
            away = away and not flat
            stranger = flat or not r["ok"] and not away and r["unknown"] >= fl.N_MATCH
            final = ("ok" if r["ok"] else "cache" if r["blocked"] else "annule" if r["stopped"] else "echec" if stranger
                     else "regard" if away and wait <= 3 else "absent")
        except SystemExit:  # camera absente ou en panne : ce n'est pas un echec du visage
            store.set_fails(uid, before)
            raise
        finally:
            publish(final, uid)
        med = lambda x: round(st.median(x), 3) if x else None
        if cmd == "test":
            return dict(ok=r["ok"], regard_absent=away, images=r["seen"], score_med=med(r["scores"]),
                        score_max=round(max(r["scores"]), 3) if r["scores"] else None)
        if r["ok"]:
            store.set_fails(uid, 0)
            return dict(ok=True, secret=secret) if secret else dict(ok=True, reason="")
        if not stranger:  # personne, ou la bonne personne qui regarde ailleurs ; interrompre n'efface pas un echec
            store.set_fails(uid, before)
        return dict(ok=False, reason="caméra masquée ou clapet fermé" if r["blocked"] else FLAT if flat else "visage non reconnu" if stranger else "recherche interrompue" if r["stopped"]
                    else "regardez l'écran avec les deux yeux" if away else r.get("framing") or "aucun visage détecté")


def handle(req, peer, store, eng, say=lambda t: None, gone=lambda: False):
    cmd, uid = req.get("cmd"), req.get("uid")
    if type(uid) is not int or not 0 < uid < 2**31:
        raise Refused("uid invalide")
    if cmd in ADMIN and peer != 0:
        raise Refused("réservé à root")
    if cmd == "cancel" and (peer in (0, uid) or greeter(peer)):
        SCAN.cancel(uid)
        return dict(ok=True)
    if peer not in (0, uid):
        raise Refused("accès refusé")
    store.drop_foreign(uid)
    if cmd == "verify" and req.get("lock") is True and not store.lock_enabled(uid):
        raise Refused("désactivé pour ce compte")
    if cmd in ("verify", "test", "login"):
        return scan(cmd, uid, peer, req.get("wait"), store, eng, gone)
    if cmd == "status":
        return dict(ok=True, enrolled=store._path(uid, "face").exists(), fails=store.fails(uid), max=MAX_FAILS,
                    login=store.login_enabled(uid), lock=store.lock_enabled(uid), secret=store._path(uid, "secret").exists())
    if cmd in ("enroll", "improve"):
        old = store.load(uid) if cmd == "improve" else None
        with SCAN.hold(uid) as cancelled:
            stop = lambda: cancelled.is_set() or gone()
            prof = improve(eng, old, say, stop) if old else enroll(eng, say, stop)
        fails = store.fails(uid)
        store.save(uid, prof)
        store.set_fails(uid, fails if old else 0)
    elif cmd == "import":
        try:
            prof = dict(v=req["v"], yaw=float(req["yaw"]))
            np.asarray(prof["v"], np.float32)
        except (KeyError, TypeError, ValueError):
            raise Refused("profil invalide")
        store.save(uid, prof)
        store.set_fails(uid, 0)
    elif cmd == "store":
        store.save_secret(uid, req.get("secret"))
    elif cmd in ("login-on", "login-off"):
        store.set_login(uid, cmd == "login-on")
    elif cmd in ("lock-on", "lock-off"):  # couper son propre visage ne demande pas de droits
        store.set_lock(uid, cmd == "lock-on")
    elif cmd == "delete":
        store.delete(uid)
    elif cmd == "reset":
        store.set_fails(uid, 0)
    else:
        raise Refused("commande inconnue")
    return dict(ok=True)


def peer_uid(conn):
    return struct.unpack("3i", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[1]


def hung_up(conn):
    try:
        return bool(select.select([conn], [], [], 0)[0]) and conn.recv(1, socket.MSG_PEEK) == b""
    except OSError:
        return True


def serve(conn, store, eng):
    peer = peer_uid(conn)
    conn.settimeout(2)
    send = lambda d: conn.sendall((json.dumps(d, ensure_ascii=False) + "\n").encode())
    cmd = uid = "?"
    try:
        data, end = b"", time.monotonic() + 3
        while not data.endswith(b"\n"):
            part = conn.recv(65536)
            data += part
            if not part or len(data) > MAX_REQUEST or time.monotonic() > end:
                raise Refused("requête invalide")
        try:
            req = json.loads(data)
        except (ValueError, RecursionError):
            raise Refused("requête invalide")
        if not isinstance(req, dict):
            raise Refused("requête invalide")
        cmd, uid = str(req.get("cmd"))[:20], str(req.get("uid"))[:12]
        res = handle(req, peer, store, eng, lambda t: send(t if isinstance(t, dict) else dict(info=t)), lambda: hung_up(conn))
    except Refused as e:
        res = dict(ok=False, reason=str(e))
    except OSError as e:
        res = dict(ok=False, reason="erreur interne")
        print(f"erreur: {e}", flush=True)
    except SystemExit as e:  # leve par la partie camera
        res = dict(ok=False, reason=str(e))
    if cmd != "status":
        print(f"cmd={cmd!r} uid={uid!r} peer={peer} ok={res['ok']} motif={res.get('reason', '')!r}", flush=True)
    try:
        send(res)
    except OSError:
        pass


def main():
    os.umask(0o077)
    key = (Path(os.environ["CREDENTIALS_DIRECTORY"]) / "facelogin-key").read_bytes()
    store, eng = Store(os.environ["STATE_DIRECTORY"], key), fl.Engine()
    path = os.path.join(os.environ["RUNTIME_DIRECTORY"], "socket")
    Path(path).unlink(missing_ok=True)
    srv = socket.socket(socket.AF_UNIX)
    srv.bind(path)
    os.chmod(path, 0o666)  # l'acces est controle par l'uid du client (SO_PEERCRED)
    srv.listen(8)
    publish("repos")
    print("prêt", flush=True)
    slots = threading.BoundedSemaphore(MAX_CLIENTS)

    def client(conn):
        try:
            with conn:
                serve(conn, store, eng)
        except Exception as e:  # une requete ne doit pas arreter le service
            print(f"erreur inattendue: {type(e).__name__}: {e}", flush=True)
        finally:
            slots.release()

    while True:
        conn, _ = srv.accept()
        if slots.acquire(blocking=False):
            threading.Thread(target=client, args=(conn,), daemon=True).start()
        else:
            conn.close()


if __name__ == "__main__":
    main()
