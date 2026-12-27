"""Visage en relief eclaire de face contre la meme image imprimee ; puis, si elles existent, rejeu des mesures reelles."""
import json, sys
from pathlib import Path
import numpy as np
import facelogin as fl
P = np.array([[170, 150], [230, 150], [200, 185], [178, 215], [222, 215]], float)
yy, xx = np.mgrid[:360, :400].astype(float)
def scene(iris, edge):
    shade = np.clip(1 - (1 - edge) * (np.abs(xx - 200) / 65) ** 3, .05, 1) * 120
    for x, y in P[:2]:
        shade[(xx - x) ** 2 + (yy - y) ** 2 < 16] = 120 * iris
    return shade.astype(np.uint8)
def obs(g): return [dict(zip(("pupil", "edge"), fl.flatness(g, P)))] * 3
assert fl.lifelike(obs(scene(.2, .2))) and not fl.lifelike(obs(scene(.8, 1))) and not fl.lifelike(obs(scene(.2, 1))) and not fl.lifelike(obs(scene(.8, .2)))
assert not fl.lifelike(obs(np.zeros((360, 400), np.uint8))) and fl.flatness(scene(.2, .2), P - 1000) == (0.0, 9.0)
J = lambda p, e: fl.lifelike([dict(pupil=p, edge=e)] * 3)
assert J(.51, .60) and J(.39, .49) and not J(.36, .64) and not J(.34, .40) and not J(.70, .70)
f = Path(sys.argv[1]) if len(sys.argv) > 1 else fl.DATA / "photo.jsonl"
if f.exists():
    R = [json.loads(l) for l in f.read_text().splitlines()]
    for t in ("vrai", "photo"):
        n = k = 0; first = []
        for e in dict.fromkeys(r["etape"] for r in R if r["type"] == t):
            S = [dict(pupil=r["pupille"], edge=r["bords_joues"]) for r in R if (r["type"], r["etape"]) == (t, e) and "pupille" in r]
            w = [fl.lifelike(S[i:i + 3]) for i in range(len(S) - 2)]; n += len(w); k += sum(w); first.append(w.index(True) + 3 if True in w else None)
        print(f"rejeu {t} : {k}/{n} groupes de 3 images juges reels ; premiere acceptation a l'image {first}")
        assert k == 0 if t == "photo" else k > .8 * n
print("leurre plat : OK")
