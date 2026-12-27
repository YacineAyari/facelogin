"""Un visage 3D synthetique doit se distinguer d'une photo plate inclinee."""
import numpy as np
from facelogin import relief, yaw_pitch, T_TURN, T_RELIEF
F = np.array([[-32, -30, 0], [32, -30, 0], [0, 5, 28], [-25, 38, 5], [25, 38, 5]], float)  # mm
def project(P, deg, axis="y", dist=500, noise=0, rng=None):
    a = np.radians(deg); c, s = np.cos(a), np.sin(a)
    R = np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]]) if axis == "y" else np.array([[1, 0, 0], [0, c, -s], [0, s, c]])
    Q = P @ R.T; p = Q[:, :2] * 500 / (dist - Q[:, 2:])
    return p + (rng.normal(0, noise, p.shape) if noise else 0)
flat = F * [1, 1, 0]
def m(P, d, **k):
    a, b = project(P, 0), project(P, d, **k)
    return abs(yaw_pitch(b)[0] - yaw_pitch(a)[0]), relief(a, b)
for d in (10, 15, 20, 25, 30, 40):
    print(f"{d:2} deg  3D rot=%.3f relief=%.3f | plat rot=%.3f relief=%.3f" % (*m(F, d), *m(flat, d)))
assert all(x > t for x, t in zip(m(F, 30), (T_TURN, T_RELIEF)))
for d in range(0, 50, 5):
    y, r = m(flat, d); assert not (y > T_TURN and r > T_RELIEF), d
rng = np.random.default_rng(0)
fp = sum((lambda q: q[0] > T_TURN and q[1] > T_RELIEF)(m(flat, d, noise=1.0, rng=rng)) for d in rng.uniform(-45, 45, 5000))
print("photo plate, bruit 1 px : images acceptees", fp, "/ 5000"); assert fp < 25
