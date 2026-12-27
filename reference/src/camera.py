#!/usr/bin/python3
"""Trouve la camera infrarouge (V4L2), sans dependance externe.

Une camera infrarouge de type Windows Hello ne propose que du gris 8 bits (GREY), contrairement a la webcam couleur.
Le choix peut etre fixe dans camera.json, a la racine de l'installation."""
import fcntl, glob, json, os, struct, sys
from pathlib import Path

COLOR = {"MJPG", "YUYV", "UYVY", "NV12", "H264", "RGB3", "BGR3", "YU12"}


def _ioctl(fd, direction, nr, buf):
    fcntl.ioctl(fd, direction << 30 | len(buf) << 16 | ord("V") << 8 | nr, buf)
    return buf


def _each(fd, nr, size, fill):
    """Enumere les reponses du pilote jusqu'a son refus."""
    for i in range(64):
        buf = bytearray(size)
        fill(buf, i)
        try:
            yield _ioctl(fd, 3, nr, buf)
        except OSError:
            return


def pick(sizes):
    """Plus petite taille suffisante : la reconnaissance n'a pas besoin de plus."""
    good = [s for s in sizes if s[0] >= 320 and s[1] >= 240]
    return min(good, key=lambda s: s[0] * s[1]) if good else max(sizes, key=lambda s: s[0] * s[1], default=None)


def describe(path):
    fd = os.open(path, os.O_RDWR | os.O_NONBLOCK)
    try:
        cap = _ioctl(fd, 2, 0, bytearray(104))
        if not struct.unpack_from("I", cap, 88)[0] & 1:  # V4L2_CAP_VIDEO_CAPTURE
            return None
        formats = [bytes(b[44:48]).decode("latin1") for b in _each(fd, 2, 64, lambda b, i: struct.pack_into("II", b, 0, i, 1))]
        sizes = []
        if "GREY" in formats:
            for b in _each(fd, 74, 44, lambda b, i: struct.pack_into("I4s", b, 0, i, b"GREY")):
                kind, *v = struct.unpack_from("7I", b, 8)
                # taille fixe, ou plage (largeur min, max, pas, hauteur min, max, pas)
                sizes.append((v[0], v[1]) if kind == 1 else (max(v[0], min(v[1], 640)), max(v[3], min(v[4], 480))))
        return dict(device=path, name=bytes(cap[16:48]).split(b"\0")[0].decode("utf-8", "replace"), formats=formats, sizes=sizes)
    finally:
        os.close(fd)


def stable(path):
    """Nom qui ne change pas au redemarrage, contrairement a /dev/videoN."""
    links = [l for l in glob.glob("/dev/v4l/by-path/*") if os.path.realpath(l) == os.path.realpath(path)]
    return min(links, key=lambda l: ("usbv" in l, l), default=path)


def candidates(found):
    out = [dict(device=c["device"], name=c["name"], width=pick(c["sizes"])[0], height=pick(c["sizes"])[1])
           for c in found if c and c["sizes"] and not COLOR & set(c["formats"])]
    return sorted(out, key=lambda c: not any(w in c["name"].lower() for w in (" ir", "infrared", "hello")))


def detect():
    found = []
    for p in sorted(glob.glob("/dev/video*")):
        try:
            found.append(describe(p))
        except OSError:
            continue
    return [dict(c, device=stable(c["device"])) for c in candidates(found)]


def select(root):
    """Camera fixee par camera.json si elle est presente, sinon la premiere detectee ; None si aucune."""
    try:
        c = json.loads(Path(root, "camera.json").read_text())
        if os.path.exists(c["device"]) and int(c["width"]) > 0 and int(c["height"]) > 0:
            return c
    except (OSError, ValueError, KeyError, TypeError):
        pass
    return next(iter(detect()), None)


if __name__ == "__main__":
    c = detect()
    if not c:
        sys.exit("Aucune caméra infrarouge compatible (format GREY) trouvée.")
    print(json.dumps(c[0], ensure_ascii=False))
    for other in c[1:]:
        print("autre caméra possible :", json.dumps(other, ensure_ascii=False), file=sys.stderr)
