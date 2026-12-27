#!/usr/bin/env python3
"""Moteur de reconnaissance : camera et analyse d'image, dans un processus isole qui ne decide rien.

Il ne connait ni les visages enregistres, ni la cle, ni les mots de passe. Pour chaque image, il envoie au service des
mesures et un vecteur ; c'est le service (Rust) qui compare et decide. Une demande : {"secondes": N}. La camera s'eteint
des que le service raccroche."""
import json, os, pwd, select, socket, struct, sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))
import facelogin as fl

MAX_SECONDS = 180


def gone(conn):
    try:
        return bool(select.select([conn], [], [], 0)[0]) and conn.recv(1, socket.MSG_PEEK) == b""
    except OSError:
        return True


def describe(eng, o):
    g = o and o["gaze"]
    return dict(consigne=eng.hint, cadre=eng.box, visage=o and dict(
        v=o["v"].tolist(), lacet=o["yaw"], yeux=g["open"] if g else None, haut=g["up"] if g else None, pupille=o["pupil"],
        cotes=o["edge"], sature=o["sat"], contraste=o["contrast"]))


def serve(conn, eng, client):
    uid = struct.unpack("3i", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[1]
    if uid != client:
        print(f"client refuse : uid={uid}", flush=True)
        return
    conn.settimeout(3)
    send = lambda d: conn.sendall((json.dumps(d, allow_nan=False) + "\n").encode())
    seconds = json.loads(conn.makefile("rb").readline(200))["secondes"]
    if type(seconds) is not int or not 0 < seconds <= MAX_SECONDS:
        raise ValueError("duree invalide")
    try:
        with fl.Camera() as cam:
            cam.stop = lambda: gone(conn)
            for _, o in fl.observe(cam, eng, seconds):
                send(describe(eng, o))
        send(dict(fin="masquee" if cam.blocked else "finie"))
    except SystemExit as e:  # leve par la partie camera
        send(dict(fin="panne", motif=str(e)[:200]))


def main():
    os.umask(0o077)
    client = pwd.getpwnam(os.environ.get("SERVICE_COMPTE", "facelogin")).pw_uid
    eng, path = fl.Engine(), os.path.join(os.environ["RUNTIME_DIRECTORY"], "socket")
    Path(path).unlink(missing_ok=True)
    srv = socket.socket(socket.AF_UNIX)
    srv.bind(path)
    os.chmod(path, 0o666)  # l'acces est controle par l'uid du client (SO_PEERCRED)
    srv.listen(4)
    print("prêt", flush=True)
    while True:
        conn, _ = srv.accept()
        with conn:
            try:
                serve(conn, eng, client)
            except (OSError, ValueError, KeyError, TypeError, UnicodeError) as e:  # client parti ou demande invalide
                if not isinstance(e, (BrokenPipeError, ConnectionResetError)):
                    print(f"erreur: {type(e).__name__}: {e}", flush=True)


if __name__ == "__main__":
    main()
