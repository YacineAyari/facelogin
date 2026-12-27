"""Convertit les trois modeles d'origine vers le format de notre lecteur (rust/modele). Outil de preparation : il n'est
jamais installe. Memes poids ; seules les etapes « normalisation » sont fondues dans la convolution voisine.
usage : convertir.py MODELES SORTIE    (paquets : onnx, ai-edge-litert)"""
import struct, sys
from pathlib import Path
import numpy as np, onnx
from onnx import helper as h, numpy_helper as nh

CONV, ADD, POOL, DOUBLE, WIDEN, SIGMOID = range(6)


class Out:
    """Ecrit le modele. `at` : nom d'une image intermediaire -> (numero, canaux)."""

    def __init__(self, shape, name):
        self.shape, self.at, self.ops, self.convs = shape, {name: (0, shape[2])}, [], {}

    def op(self, kind, src, name, chans, *rest):
        self.ops.append([struct.pack("<II", kind, self.at[src][0]), *rest]); self.at[name] = (len(self.ops), chans); return len(self.ops) - 1

    def conv(self, src, name, w, b, stride, pads, dw, fill=0.0):  # w : [sortie][h][l][entree] (ou [canal][h][l] si dw)
        slope = np.ones(len(w)); i = self.op(CONV, src, name, len(w), None); self.convs[name] = c = dict(w=np.float64(w), b=np.float64(b), slope=slope, head=(int(dw), *w.shape[1:3], *stride, *pads, len(w), fill)); self.ops[i][1] = c

    def save(self, path, outputs):
        f = lambda a: np.asarray(a, "<f4").tobytes(); body = b""
        for op in self.ops:
            for x in op: body += x if isinstance(x, bytes) else struct.pack("<10If", *x["head"]) + f(x["w"]) + f(x["b"]) + f(x["slope"]) if isinstance(x, dict) else f(x["slope"] if isinstance(x, dict) else x)
        head = b"FLMODEL1" + struct.pack("<5I", *self.shape, len(self.ops), len(outputs))
        path.write_bytes(head + body + struct.pack(f"<{len(outputs)}I", *(self.at[o][0] for o in outputs)))
        print(f"{path.name} : {len(self.ops)} operations, {path.stat().st_size / 1e6:.1f} Mo, sorties {len(outputs)}")


def from_onnx(path, out, size=None):
    g = onnx.load(path).graph; I = {i.name: nh.to_array(i) for i in g.initializer}; d = [x.dim_value for x in g.input[0].type.tensor_type.shape.dim]
    hw = size or d[2:]; o = Out([*hw, d[1]], g.input[0].name); uses = {}; shift, scale = 0.0, 1.0; bn = None
    for n in g.node:
        for i in n.input: uses[i] = uses.get(i, 0) + 1
    const = {n.output[0]: nh.to_array(n.attribute[0].t) for n in g.node if n.op_type == "Constant"}; I |= const
    for n in g.node:
        a = {x.name: h.get_attribute_value(x) for x in n.attribute}; x, y, k = n.input[0] if n.input else None, n.output[0], n.op_type
        same = lambda: o.at.__setitem__(y, o.at[x])
        if k == "Constant": continue
        if k == "Sub": shift = float(I[n.input[1]].item()); same()  # preparation de l'image : (x - shift) * scale
        elif k == "Mul": scale = float(I[n.input[1]].item()); same()
        elif k == "Conv":
            w = np.float64(I[n.input[1]]); b = np.float64(I[n.input[2]]) if len(n.input) > 2 else np.zeros(len(w)); dw = a.get("group", 1) > 1; fill = 0.0
            assert a.get("dilations", [1, 1]) == [1, 1] and a.get("group", 1) in (1, len(w))
            if o.at[x][0] == 0 and (shift, scale) != (0, 1): b = b - w.sum((1, 2, 3)) * shift * scale; w = w * scale; fill = shift
            o.conv(x, y, w[:, 0] if dw else w.transpose(0, 2, 3, 1), b, a.get("strides", [1, 1]), a.get("pads", [0] * 4), dw, fill)
        elif k == "BatchNormalization":
            s, b, mean, var = (np.float64(I[i]) for i in n.input[1:5]); m = s / np.sqrt(var + a.get("epsilon", 1e-5)); b = b - mean * m
            c = o.convs.get(x)
            if c and (c["slope"] == 1).all() and uses[x] == 1: c["w"] *= m.reshape(-1, *[1] * (c["w"].ndim - 1)); c["b"] = c["b"] * m + b; o.convs[y] = c
            else: bn = (m, b)  # fondue dans la couche suivante
            same()
        elif k in ("Relu", "PRelu"):
            assert uses[x] == 1; o.convs[x]["slope"] = np.zeros(o.at[x][1]) if k == "Relu" else np.float64(I[n.input[1]]).ravel(); same()
        elif k in ("Dropout", "Flatten", "Identity"): same()
        elif k == "Gemm":
            assert a.get("alpha", 1) == a.get("beta", 1) == 1 and a.get("transA", 0) == 0; w = np.float64(I[n.input[1]]); w = w if a.get("transB", 0) else w.T; c = o.at[x][1]; side = int((w.shape[1] // c) ** .5)
            w, b = w.reshape(len(w), c, side, side).transpose(0, 2, 3, 1), np.float64(I[n.input[2]])
            if bn: b = b + (w * bn[1]).sum((1, 2, 3)); w = w * bn[0]; bn = None
            o.conv(x, y, w, b, [1, 1], [0] * 4, False)
        elif k == "MaxPool": assert a["kernel_shape"] == a["strides"] == [2, 2] and not any(a.get("pads", [0])); o.op(POOL, x, y, o.at[x][1])
        elif k == "Resize": assert I[n.input[2]].tolist() == [1, 1, 2, 2] and a["mode"] == b"nearest"; o.op(DOUBLE, x, y, o.at[x][1])
        elif k == "Add": s = dict(slope=np.ones(o.at[x][1])); o.op(ADD, x, y, o.at[x][1], struct.pack("<I", o.at[n.input[1]][0]), Slope(s)); o.convs[y] = s
        elif k == "Transpose": assert a["perm"] == [0, 2, 3, 1]; same()
        elif k == "Reshape": assert I[n.input[1]].tolist() == [1, -1, o.at[x][1]]; same()
        elif k == "Sigmoid": o.op(SIGMOID, x, y, o.at[x][1])
        else: raise SystemExit(f"operation inconnue : {k}")
    assert bn is None; o.save(out, [v.name for v in g.output])


class Slope:  # pente connue seulement apres l'operation suivante
    def __init__(self, d): self.d = d
    def __array__(self, dtype=None, copy=None): return np.asarray(self.d["slope"], dtype)


def from_tflite(path, out):
    from ai_edge_litert.interpreter import Interpreter, OpResolverType
    it = Interpreter(str(path), experimental_op_resolver_type=OpResolverType.BUILTIN_WITHOUT_DEFAULT_DELEGATES, experimental_preserve_all_tensors=True); it.allocate_tensors()
    T = {d["index"]: [int(x) for x in d["shape"]] for d in it.get_tensor_details()}; i = int(it.get_input_details()[0]["index"]); o = Out(T[i][1:], i); C = {}
    const = lambda i: C[i] if i in C else it.get_tensor(i)
    for op in it._get_ops_details():
        k, a, y = op["op_name"], [int(x) for x in op["inputs"] if x >= 0], int(op["outputs"][0]); x = a[0]
        if k == "DEQUANTIZE": C[y] = it.get_tensor(x).astype(np.float32)
        elif k in ("CONV_2D", "DEPTHWISE_CONV_2D"):
            w, dw = const(a[1]), k[0] == "D"; w = w[0].transpose(2, 0, 1) if dw else w; s = [-(-T[x][j] // T[y][j]) for j in (1, 2)]; p = [max((T[y][j + 1] - 1) * s[j] + w.shape[j + 1] - T[x][j + 1], 0) for j in (0, 1)]
            o.conv(x, y, w, const(a[2]), s, [p[0] // 2, p[1] // 2, p[0] - p[0] // 2, p[1] - p[1] // 2], dw)
        elif k == "PRELU": o.convs[x]["slope"] = const(a[1]).ravel(); o.at[y] = o.at[x]
        elif k == "ADD": s = dict(slope=np.ones(T[x][3])); o.op(ADD, x, y, T[x][3], struct.pack("<I", o.at[a[1]][0]), Slope(s)); o.convs[y] = s
        elif k == "MAX_POOL_2D": assert T[y][1] * 2 == T[x][1]; o.op(POOL, x, y, T[x][3])
        elif k == "PAD": q = const(a[1]).tolist(); assert q[:3] == [[0, 0]] * 3 and q[3][0] == 0; o.op(WIDEN, x, y, T[y][3], struct.pack("<I", T[y][3]))
        elif k == "LOGISTIC": o.op(SIGMOID, x, y, T[x][3])
        elif k == "RESHAPE": o.at[y] = o.at[x]
        else: raise SystemExit(f"operation inconnue : {k}")
    o.save(out, [int(d["index"]) for d in it.get_output_details()])


if __name__ == "__main__":
    M, S = Path(sys.argv[1]), Path(sys.argv[2])
    from_onnx(M / "face_detection_yunet_2023mar.onnx", S / "detection.flm", [384, 416])
    from_onnx(M / "face_recognition_sface_2021dec.onnx", S / "reconnaissance.flm")
    from_tflite(M / "face_landmarks.tflite", S / "points.flm")
