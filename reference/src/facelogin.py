#!/usr/bin/env python3
"""Prototype de reconnaissance faciale infrarouge.

Aucune image n'est enregistree : seulement des vecteurs numeriques et des mesures.
Ce prototype n'ouvre aucune session et ne touche pas a PAM.
"""
import argparse, fcntl, json, os, random, statistics as st, struct, sys, time
from pathlib import Path

os.environ.setdefault("OPENCV_LOG_LEVEL", "ERROR")
import cv2
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import camera
from regard import Gaze

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "data"
PROFILE = DATA / "profil.npz"
MEASURES = DATA / "mesures.jsonl"
GAZE = DATA / "regard.jsonl"
W, H = 400, 360     # taille par defaut ; la vraie vient de la camera detectee

# Seuils provisoires, a regler avec les mesures reelles.
T_MATCH = 0.65      # similarite cosinus (mesure : bonne personne 0,75+, photo imprimee 0,59-, autre personne 0,37-)
# Leurre plat, mediane de N_MATCH images, mesure le soir et en plein jour
T_PUPIL = 0.35      # contraste sombre minimal dans CHAQUE oeil, par rapport a la peau
T_EDGE = 0.65       # luminosite maximale des cotes du visage par rapport aux joues : le relief les assombrit
T_FLAT = 1.6        # rapport cotes / pupille maximal (plein jour : vrai visage 1,17 en mediane ; photo jamais sous 2,5)
N_MATCH = 3         # images concordantes exigees, a la suite
T_FRONT = 0.25      # ecart de lacet accepte pour "regarde l'ecran"
T_OPEN = 0.11       # ouverture minimale de CHAQUE oeil (ecran : 0,16+, 0,10 a 0,18 en plein jour ; ferme : 0,06-)
T_CUT = 0.10        # part du visage pouvant sortir par le bas (mesure : score median 0,92 au lieu de 0,95)
T_TURN = 0.18       # lacet exige pour le geste
T_RELIEF = 0.05     # deformation non plane exigee pendant le geste


def shutter_closed(device):
    """Indicateur materiel du clapet (V4L2_CID_PRIVACY).

    Le pilote garde la derniere valeur connue et ne la rafraichit que camera allumee : ne jamais
    s'y fier avant d'avoir recu des images, sinon un clapet rouvert reste vu comme ferme."""
    try:
        fd = os.open(device, os.O_RDWR)
    except OSError:
        return False
    try:
        return struct.unpack("Ii", fcntl.ioctl(fd, 0xC008561B, struct.pack("Ii", 0x009A0910, 0)))[1] == 1
    except OSError:
        return False
    finally:
        os.close(fd)


def featureless(f):
    """Image sans detail : objectif couvert. Une scene normale donne un detail d'environ 4,6 pour 43 de luminosite."""
    small = cv2.resize(cv2.GaussianBlur(f.astype(np.float32), (9, 9), 0), (100, 90), interpolation=cv2.INTER_AREA)
    detail, mean = float(np.abs(cv2.Laplacian(small, cv2.CV_32F)).mean()), float(f.mean())
    return detail < 0.03 * mean or (mean < 6 and detail < 0.8)


class Camera:
    stop = staticmethod(lambda: False)  # permet d'interrompre meme si toutes les images sont noires
    blocked = False                     # clapet ferme ou objectif couvert
    cap = None
    device, size = "", (W, H)

    def __enter__(self):
        found = camera.select(ROOT)
        if not found:
            sys.exit("aucune caméra infrarouge compatible")
        self.device, self.size = found["device"], (int(found["width"]), int(found["height"]))
        self.cap = cv2.VideoCapture(self.device, cv2.CAP_V4L2)
        if not self.cap.isOpened():
            sys.exit("caméra infrarouge inaccessible")
        self.cap.set(cv2.CAP_PROP_FOURCC, cv2.VideoWriter_fourcc(*"GREY"))
        self.cap.set(cv2.CAP_PROP_FRAME_WIDTH, self.size[0])
        self.cap.set(cv2.CAP_PROP_FRAME_HEIGHT, self.size[1])
        self.cap.set(cv2.CAP_PROP_CONVERT_RGB, 0)
        return self

    def __exit__(self, *_):
        if self.cap:
            self.cap.release()

    def lit(self, seconds):
        """Images eclairees par l'emetteur IR, sans la lumiere ambiante. S'arrete si la camera est masquee.

        L'emetteur n'eclaire qu'une image sur deux : l'autre, noire la nuit, montre la lumiere du jour. Elle est
        retiree de l'image eclairee et n'est jamais analysee. Une camera sans alternance donne ses images telles quelles."""
        last, last_gap, alternating = None, 0.0, 0
        end, fails, empty, dark, shut = time.monotonic() + seconds, 0, 0, 0, 0
        while not self.blocked and time.monotonic() < end and not self.stop():
            ok, f = self.cap.read()
            shut = shut + 1 if shutter_closed(self.device) else 0
            if shut >= 4:  # confirme sur 0,25 s, sans image nette entre-temps
                self.blocked = True
                break
            if not ok:
                fails += 1
                if fails > 10:
                    sys.exit("la caméra infrarouge ne renvoie plus d'images")
                continue
            f = np.asarray(f, np.uint8)
            if f.size != self.size[0] * self.size[1]:
                sys.exit(f"format d'image inattendu : {f.shape}")
            f = f.reshape(self.size[1], self.size[0])
            mean, before, last = float(f.mean()), last, f
            gap, margin = mean - float(before.mean()) if before is not None else 0.0, 2 + .03 * mean
            if mean <= 1:
                last_gap = gap
                dark += 1
                self.blocked = dark >= 15  # 1 s sans aucune image eclairee
                continue
            dark = 0
            if gap < -margin and last_gap > margin:
                last_gap, alternating = gap, 4
                continue
            out = f
            if gap > margin and (last_gap < -margin or before.mean() <= 1):
                out, alternating = cv2.subtract(f, before), 4
            elif alternating:  # image perdue par la camera : impossible de savoir si elle est eclairee
                alternating, last_gap = alternating - 1, gap
                continue
            last_gap = gap
            if featureless(f):
                empty += 1
            else:
                empty = shut = 0  # une image nette prime sur l'indicateur
            if empty >= 6:  # 0,8 s d'images sans detail
                self.blocked = True
                break
            yield out


def yaw_pitch(p):
    """p : oeil, oeil, nez, bouche, bouche. Valeurs stables pour une photo inclinee."""
    eye, mouth = (p[0] + p[1]) / 2, (p[3] + p[4]) / 2
    x, y = p[1] - p[0], mouth - eye
    a, b = np.linalg.solve(np.stack([x, y], 1), p[2] - eye)
    return float(a), float(b)


def relief(ref, p):
    """Residu apres le meilleur ajustement affine : proche de 0 pour un objet plat."""
    A = np.c_[ref, np.ones(5)]
    res = p - A @ np.linalg.lstsq(A, p, rcond=None)[0]
    return float(np.sqrt((res ** 2).sum(1).mean()) / np.linalg.norm(p[1] - p[0]))


def flatness(gray, p):
    """Indices de relief sans aucun geste : (contraste de la pupille, luminosite des cotes du visage), en part de la peau.
    Une feuille imprimee a des pupilles pales et des cotes aussi eclaires que les joues. En cas de doute : (0, 9), refuse."""
    M = cv2.estimateAffinePartial2D(p.astype(np.float32), np.float32([[44, 52], [84, 52], [64, 76], [48, 98], [80, 98]]))[0]
    if M is None:
        return 0.0, 9.0
    a = cv2.warpAffine(gray, M, (128, 128)).astype(np.float32)  # visage redresse, taille constante
    mean = lambda x0, x1, y0, y1: float(a[y0:y1, x0:x1].mean())
    skin = (mean(48, 80, 22, 38) + mean(30, 46, 68, 84) + mean(82, 98, 68, 84)) / 3 + 1
    r, dark = max(int(np.linalg.norm(p[1] - p[0]) * .18), 4), []
    for x, y in p[:2].astype(int):
        e = gray[max(y - r, 0):y + r, max(x - r, 0):x + r]
        if e.size < 16:
            return 0.0, 9.0
        dark.append(float(np.median(e)) - float(e.min()))
    return min(dark) / skin, (mean(18, 26, 68, 84) + mean(102, 110, 68, 84)) / 2 / skin


def lifelike(obs):
    """Vrai si ces images montrent un visage en relief, et non une photo plate."""
    pupil, edge = (st.median(o[k] for o in obs) for k in ("pupil", "edge"))
    return pupil >= T_PUPIL and edge <= min(T_EDGE, T_FLAT * pupil)


class Engine:
    def __init__(self):
        m = ROOT / "models"
        self.det = cv2.FaceDetectorYN.create(str(m / "face_detection_yunet_2023mar.onnx"), "", (W, H), 0.6)
        self.hint, self.box = "aucun visage visible", None
        self.rec = cv2.FaceRecognizerSF.create(str(m / "face_recognition_sface_2021dec.onnx"), "")
        self.gaze = Gaze(m / "face_landmarks.tflite")
        self.clahe = cv2.createCLAHE(2.0, (8, 8))

    def analyse(self, gray):
        """Retourne (nombre de visages, observation ou None). `hint` donne la consigne de cadrage, `box` la position.
        Un menton legerement coupe reste exploitable : l'observation est alors rendue avec sa consigne."""
        self.box = None
        H, W = gray.shape
        self.det.setInputSize((W, H))
        img = cv2.cvtColor(self.clahe.apply(gray), cv2.COLOR_GRAY2BGR)
        faces = self.det.detect(img)[1]
        if faces is None:
            self.hint = "surexposé" if gray.mean() > 100 else "aucun visage visible"
            return 0, None
        if len(faces) != 1:
            self.hint = "plusieurs visages visibles"
            return len(faces), None
        f = faces[0]
        x, y, w, h = f[:4]
        x0, y0 = max(int(x), 0), max(int(y), 0)
        crop = gray[y0:int(y + h), x0:int(x + w)]
        self.box = float((x + w / 2) / W), float((y + h / 2) / H), float(w / W)
        self.hint = ("inclinez l'écran vers le bas ou remontez-vous" if y + h > H - 4 else
                     "inclinez l'écran vers le haut ou baissez-vous" if y < 4 else
                     "recentrez-vous" if x < 4 or x + w > W - 4 else
                     "approchez-vous" if w < 70 else "")
        cut = self.hint.startswith("inclinez l'écran vers le bas") and y >= 4 and x >= 4 and x + w <= W - 4 and w >= 70 \
            and (y + h - H) / h <= T_CUT
        if self.hint and not cut or crop.size == 0:
            return 1, None
        p = f[4:14].reshape(5, 2).astype(float)
        v = self.rec.feature(self.rec.alignCrop(img, f)).flatten()
        r = max(int(np.linalg.norm(p[1] - p[0]) * 0.18), 3)
        glint = []
        for ex, ey in p[:2].astype(int):
            e = gray[max(ey - r, 0):ey + r, max(ex - r, 0):ex + r]
            if e.size:
                glint.append((float(e.max()) - float(np.median(e))) / 255)
        yaw, pitch = yaw_pitch(p)
        g = self.gaze.measure(img, f)
        pupil, edge = flatness(gray, p)
        return 1, dict(v=v / np.linalg.norm(v), p=p, gaze=g, yaw=yaw, pitch=pitch, size=float(w), pupil=pupil, edge=edge,
                       lum=float(crop.mean()), contrast=float(crop.std()),
                       sat=float((crop > 250).mean()), glint=min(glint, default=0.0))


def observe(cam, eng, seconds):
    for frame in cam.lit(seconds):
        n, o = eng.analyse(frame)
        yield n, o


def save_private(path, writer):
    DATA.mkdir(mode=0o700, exist_ok=True)
    tmp = path.with_name("." + path.name)
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "wb") as fh:
        writer(fh)
    os.replace(tmp, path)


def load():
    if not PROFILE.exists():
        sys.exit("Aucun visage enregistré. Lancez d'abord : ./facelogin enregistrer")
    with np.load(PROFILE, allow_pickle=False) as d:
        return {k: d[k] for k in d.files}


def attentive(prof, o):
    """Tete face a l'ecran et les deux yeux ouverts vers lui."""
    return bool(o["gaze"]) and min(o["gaze"]["open"]) >= T_OPEN and abs(o["yaw"] - float(prof["yaw"])) < T_FRONT


def similarity(prof, v):
    return float(np.sort(prof["v"] @ v)[-3:].mean())


def cmd_check(_):
    eng, obs, total, multi = Engine(), [], 0, 0
    with Camera() as cam:
        print("Regardez l'écran pendant 15 secondes et ajustez votre position...")
        for n, o in observe(cam, eng, 15):
            print(f"\r\033[K  {eng.hint or 'cadrage correct'}", end="", flush=True)
            total += 1
            multi += n > 1
            if o:
                obs.append(o)
    print(f"\nImages éclairées : {total} | visage exploitable : {len(obs)} | plusieurs visages : {multi}")
    for k in ("size", "lum", "contrast", "sat", "glint", "yaw", "pitch"):
        if obs:
            x = [o[k] for o in obs]
            print(f"  {k:9} médiane={st.median(x):8.3f}  écart-type={st.pstdev(x):.3f}")


def cmd_try(_):
    """Verifie que la camera fournit des images infrarouges eclairees. Utilise par l'installateur."""
    eng, lit, face = Engine(), 0, 0
    with Camera() as cam:
        for n, _o in observe(cam, eng, 4):
            lit += 1
            face += n > 0
        blocked, name = cam.blocked, cam.device
    print(f"{name} : {lit} images éclairées, visage visible sur {face}")
    if blocked or lit < 5:
        sys.exit("La caméra ne fournit pas d'image exploitable : ouvrez son clapet et vérifiez que son éclairage infrarouge s'allume. "
                 "Sur certains PC, Linux ne l'active pas : voir le projet linux-enable-ir-emitter.")


POSES = [("face", "Regardez l'écran, tête droite"),
         ("gauche", "Tournez légèrement la tête vers VOTRE GAUCHE"),
         ("droite", "Tournez légèrement la tête vers VOTRE DROITE"),
         ("haut", "Levez légèrement le menton"),
         ("bas", "Baissez légèrement le menton")]


def cmd_enroll(_):
    if PROFILE.exists() and input("Un visage est déjà enregistré. Le remplacer ? [o/N] ").lower() != "o":
        return
    eng, kept, front, left = Engine(), [], None, 0.0
    for name, text in POSES:
        input(f"\n{text}, puis appuyez sur Entrée et ne bougez plus.")
        got = []
        with Camera() as cam:
            for n, o in observe(cam, eng, 20):
                if not o:
                    print(f"\r\033[K  {len(got)}/8  {eng.hint}", end="", flush=True)
                    continue
                if o["sat"] > 0.25 or o["contrast"] < 8:
                    continue
                if front is not None:
                    dy, dp = o["yaw"] - front["yaw"], o["pitch"] - front["pitch"]
                    good = {"gauche": abs(dy) > 0.10, "droite": dy * left < 0 and abs(dy) > 0.10,
                            "haut": abs(dp) > 0.03, "bas": abs(dp) > 0.03}[name]
                    if not good:
                        print(f"\r\033[K  {len(got)}/8  accentuez le mouvement", end="", flush=True)
                        continue
                got.append(o)
                print(f"\r\033[K  {len(got)}/8", end="", flush=True)
                if len(got) == 8:
                    break
        print()
        if len(got) < 8:
            sys.exit("Pose non captée. Rien n'a été enregistré ; relancez la commande "
                     "en vous plaçant à 40-60 cm et en accentuant le mouvement.")
        if name == "face":
            front = {k: st.median(o[k] for o in got) for k in ("yaw", "pitch")}
            front["p"] = np.median([o["p"] for o in got], 0)
        elif name == "gauche":
            left = 1.0 if st.median(o["yaw"] for o in got) > front["yaw"] else -1.0
        kept += got
    V = np.array([o["v"] for o in kept], np.float32)
    self_sim = V @ V[:8].mean(0)
    if self_sim.min() < 0.3:
        sys.exit("Captures trop différentes entre elles (une autre personne ?). Rien n'a été enregistré.")
    save_private(PROFILE, lambda fh: np.savez(fh, v=V, yaw=front["yaw"], pitch=front["pitch"],
                                              p=front["p"], left=left))
    print(f"\nVisage enregistré ({len(V)} vecteurs, aucune image).")


def attempt(prof, gesture=False, verbose=True):
    """Une tentative complete. Retourne les mesures et la decision provisoire."""
    eng, say = Engine(), (print if verbose else lambda *_: None)
    side = random.SystemRandom().choice(["gauche", "droite"])
    r = dict(scores=[], relief=[], turn=[], glint=[], lum=[], contrast=[], images=0, visages=0,
             reconnu=False, geste=False, cote=side, motif="")
    ref, streak, t0 = [], 0, time.monotonic()
    with Camera() as cam:
        say("Regardez l'écran...")
        for n, o in observe(cam, eng, 5):
            r["images"] += 1
            if not o:
                streak, ref = 0, []
                continue
            r["visages"] += 1
            s = similarity(prof, o["v"])
            r["scores"].append(s)
            for k in ("glint", "lum", "contrast"):
                r[k].append(o[k])
            if s >= T_MATCH and attentive(prof, o):
                streak += 1
                ref.append(o)
            else:
                streak, ref = 0, []
            if streak >= N_MATCH:
                r["reconnu"] = True
                break
        r["duree_reco"] = time.monotonic() - t0
        # Les mesures de relief sont aussi prises en cas d'echec, pour analyser les leurres.
        if gesture and ref:
            p0 = np.median([o["p"] for o in ref], 0)
            y0 = st.median(o["yaw"] for o in ref)
            sign = float(prof["left"]) * (1 if side == "gauche" else -1)
            say(f"Tournez la tête vers votre {side.upper()}")
            good = wrong = 0
            for n, o in observe(cam, eng, 5):
                if not o:
                    good = 0
                    if n > 1:
                        break
                    continue
                turn, rel, s = (o["yaw"] - y0) * sign, relief(p0, o["p"]), similarity(prof, o["v"])
                r["turn"].append(turn)
                r["relief"].append(rel)
                r["scores"].append(s)
                wrong = wrong + 1 if turn < -T_TURN else 0
                if wrong >= 2:
                    r["motif"] = "mauvais côté"
                    break
                good = good + 1 if turn > T_TURN and rel > T_RELIEF and s >= T_MATCH - 0.1 else 0
                if good >= 2:
                    r["geste"] = True
                    break
    r["duree"] = time.monotonic() - t0
    r["accepte"] = r["reconnu"] and (r["geste"] or not gesture)
    if not r["accepte"] and not r["motif"]:
        r["motif"] = ("aucun visage détecté" if not r["visages"] else
                      "visage non reconnu" if not r["reconnu"] else "geste insuffisant")
    return r


def summary(r):
    med = lambda x: round(st.median(x), 3) if x else None
    top = lambda x: round(max(x), 3) if x else None
    return dict(accepte=r["accepte"], motif=r["motif"], cote=r["cote"], reconnu=r["reconnu"], geste=r["geste"], images=r["images"],
                visages=r["visages"], score_med=med(r["scores"]), score_max=top(r["scores"]),
                relief_max=top(r["relief"]), rotation_max=top(r["turn"]), reflet=med(r["glint"]),
                luminosite=med(r["lum"]), contraste=med(r["contrast"]),
                duree_reco=round(r["duree_reco"], 2), duree=round(r["duree"], 2))


def show(s):
    print("ACCEPTÉ" if s["accepte"] else "REFUSÉ")
    print("  " + "  ".join(f"{k}={v}" for k, v in s.items() if k != "accepte"))


def cmd_verify(a):
    show(summary(attempt(load(), a.geste)))


def cmd_measure(a):
    prof = load()
    for i in range(a.essais):
        input(f"\n[{a.type} {i + 1}/{a.essais}] Préparez-vous puis appuyez sur Entrée.")
        s = summary(attempt(prof, a.geste))
        show(s)
        DATA.mkdir(mode=0o700, exist_ok=True)
        fd = os.open(MEASURES, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
        with os.fdopen(fd, "a") as fh:
            fh.write(json.dumps(dict(type=a.type, **s)) + "\n")


def cmd_flat(_):
    """Teste le relief de n'importe quel visage imprime, sans tenir compte de l'identite."""
    eng, ref, turn, rel, total, found, passed = Engine(), [], [], [], 0, 0, 0
    print("Présentez le visage imprimé bien de face, puis inclinez-le et courbez-le lentement (20 s).")
    with Camera() as cam:
        for n, o in observe(cam, eng, 20):
            total += 1
            print(f"\r\033[K  {eng.hint or 'visage détecté'}", end="", flush=True)
            if not o:
                continue
            found += 1
            if len(ref) < 5:
                ref.append(o)
                p0, y0 = np.median([x["p"] for x in ref], 0), st.median(x["yaw"] for x in ref)
                continue
            turn.append(abs(o["yaw"] - y0))
            rel.append(relief(p0, o["p"]))
            passed += turn[-1] > T_TURN and rel[-1] > T_RELIEF
    print(f"\nImages : {total} | visage détecté : {found} | images imitant un vrai relief : {passed}")
    if rel:
        print(f"  relief   médiane={st.median(rel):.3f} max={max(rel):.3f} (seuil {T_RELIEF})")
        print(f"  rotation médiane={st.median(turn):.3f} max={max(turn):.3f} (seuil {T_TURN})")


def cmd_report(_):
    if not MEASURES.exists():
        sys.exit("Aucune mesure.")
    rows = [json.loads(l) for l in MEASURES.read_text().splitlines()]
    print(f"{'type':10}{'essais':>7}{'reconnus':>9}{'acceptés':>9}{'score max':>16}{'relief max':>16}{'reflet':>16}")
    for t in dict.fromkeys(r["type"] for r in rows):
        g = [r for r in rows if r["type"] == t]
        def span(k):
            x = [r[k] for r in g if r[k] is not None]
            return f"{min(x):.2f} à {max(x):.2f}" if x else "-"
        print(f"{t:10}{len(g):7}{sum(r['reconnu'] for r in g):9}{sum(r['accepte'] for r in g):9}"
              f"{span('score_max'):>16}{span('relief_max'):>16}{span('reflet'):>16}")


PHASES = [("ecran", "Regardez le CENTRE de l'écran, normalement"),
          ("ecran", "Promenez votre regard sur TOUT l'écran, tête presque immobile"),
          ("fermes", "FERMEZ LES DEUX YEUX (un bip signale la fin)"),
          ("un_oeil", "Fermez UN SEUL oeil"),
          ("ailleurs", "Tête droite, regardez À CÔTÉ de l'écran, à gauche puis à droite"),
          ("ailleurs", "Tête droite, regardez le CLAVIER, sous l'écran"),
          ("tete", "Tournez la tête et regardez ailleurs")]


def cmd_gaze(_):
    """Mesure guidee du regard ; seuls des nombres sont enregistres."""
    eng, rows = Engine(), []
    input("7 étapes de 5 secondes. Placez-vous normalement, puis appuyez sur Entrée.")
    for i, (label, text) in enumerate(PHASES):
        print(f"\n[{i + 1}/{len(PHASES)}] {text}", flush=True)
        time.sleep(3)
        print("  mesure en cours...", flush=True)
        n0 = len(rows)
        with Camera() as cam:
            for _, o in observe(cam, eng, 5):
                if o and o["gaze"]:
                    rows.append(dict(phase=i, type=label, yaw=o["yaw"], pitch=o["pitch"], size=o["size"],
                                     lum=o["lum"], **o["gaze"]))
        print(f"\a  terminé ({len(rows) - n0} images)", flush=True)
    save_private(GAZE, lambda fh: fh.write("".join(json.dumps(r) + "\n" for r in rows).encode()))
    print("\nMesures enregistrées. Vous pouvez me le dire.")


def cmd_delete(_):
    for p in (PROFILE, MEASURES, GAZE):
        p.unlink(missing_ok=True)
    print("Données faciales et mesures supprimées.")


def main():
    ap = argparse.ArgumentParser(prog="facelogin")
    sp = ap.add_subparsers(required=True, metavar="commande")
    for name, fn, h in [("camera", cmd_check, "tester la caméra et la détection"),
                        ("essai-camera", cmd_try, "vérifier les images infrarouges"),
                        ("enregistrer", cmd_enroll, "enregistrer votre visage"),
                        ("verifier", cmd_verify, "faire une tentative"),
                        ("mesurer", cmd_measure, "essais étiquetés (vrai visage ou leurre)"),
                        ("leurre", cmd_flat, "tester le relief d'un visage imprimé quelconque"),
                        ("regard", cmd_gaze, "mesurer les yeux et le regard (guidé, 1 minute)"),
                        ("rapport", cmd_report, "résumer les mesures"),
                        ("supprimer", cmd_delete, "effacer toutes les données faciales")]:
        p = sp.add_parser(name, help=h)
        p.set_defaults(fn=fn)
        if name in ("verifier", "mesurer"):
            p.add_argument("--geste", action="store_true", help="exiger aussi une rotation de la tête")
        if name == "mesurer":
            p.add_argument("type", choices=["moi", "papier", "ecran", "video", "autre"])
            p.add_argument("--essais", type=int, default=5)
    a = ap.parse_args()
    try:
        a.fn(a)
    except (KeyboardInterrupt, EOFError):
        print("\nInterrompu.")


if __name__ == "__main__":
    main()
