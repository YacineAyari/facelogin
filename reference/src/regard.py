"""Ouverture des yeux et direction du regard, a partir de 478 points du visage (iris compris)."""
from pathlib import Path
import cv2
import numpy as np
from ai_edge_litert.interpreter import Interpreter

# coin, coin, (paupiere haute, basse) x3, centre de l'iris
EYES = ((33, 133, ((160, 144), (159, 145), (158, 153)), 468),
        (362, 263, ((385, 380), (386, 374), (387, 373)), 473))


class Gaze:
    def __init__(self, model):
        self.net = Interpreter(str(model), num_threads=2)
        self.net.allocate_tensors()
        self.inp = self.net.get_input_details()[0]["index"]
        out = self.net.get_output_details()
        self.pts = next(d["index"] for d in out if d["shape"][-1] == 1434)
        self.score = next(d["index"] for d in out if d["name"] == "Identity_1")

    def measure(self, img, face):
        """img BGR, face = ligne YuNet. None si les points ne sont pas fiables."""
        x, y, w, h = face[:4]
        p = face[4:14].reshape(5, 2)
        ang = np.degrees(np.arctan2(*(p[1] - p[0])[::-1]))
        size = 1.5 * max(w, h)
        M = cv2.getRotationMatrix2D((float(x + w / 2), float(y + h / 2)), float(ang), 256 / float(size))
        M[:, 2] += 128 - np.array([x + w / 2, y + h / 2])
        crop = cv2.cvtColor(cv2.warpAffine(img, M, (256, 256)), cv2.COLOR_BGR2RGB)
        self.net.set_tensor(self.inp, crop[None].astype(np.float32) / 255)
        self.net.invoke()
        if float(self.net.get_tensor(self.score).ravel()[0]) < 0.5:
            return None
        L = self.net.get_tensor(self.pts).reshape(478, 3)
        v = L[10] - L[152]  # du menton au front ; angle mesure : 8 de face, 43 menton tres leve, -20 baisse
        up = float(np.degrees(np.arctan2(v[2], np.linalg.norm(v[:2]))))
        L = L[:, :2]
        opened, gx, gy = [], [], []
        for a, b, lids, iris in EYES:
            axis = L[b] - L[a]
            width = np.linalg.norm(axis)
            if width < 1:
                return None
            ux = axis / width
            uy = np.array([-ux[1], ux[0]])
            d = L[iris] - (L[a] + L[b]) / 2
            opened.append(float(np.mean([np.linalg.norm(L[u] - L[v]) for u, v in lids]) / width))
            gx.append(float(d @ ux / width))
            gy.append(float(d @ uy / width))
        return dict(open=opened, gx=gx, gy=gy, up=up)
