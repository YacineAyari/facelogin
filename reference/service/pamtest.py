"""Essaie un service PAM avec un mot de passe volontairement faux."""
import ctypes as C, sys
class Msg(C.Structure): _fields_ = [("style", C.c_int), ("msg", C.c_char_p)]
class Resp(C.Structure): _fields_ = [("resp", C.c_void_p), ("code", C.c_int)]
CONV = C.CFUNCTYPE(C.c_int, C.c_int, C.POINTER(C.POINTER(Msg)), C.POINTER(C.POINTER(Resp)), C.c_void_p)
class Conv(C.Structure): _fields_ = [("conv", CONV), ("data", C.c_void_p)]
libc = C.CDLL("libc.so.6"); pam = C.CDLL("libpam.so.0")
libc.calloc.restype = libc.strdup.restype = C.c_void_p; libc.calloc.argtypes = [C.c_size_t] * 2
pam.pam_start.argtypes = [C.c_char_p, C.c_char_p, C.POINTER(Conv), C.POINTER(C.c_void_p)]
for f in (pam.pam_authenticate, pam.pam_acct_mgmt, pam.pam_setcred, pam.pam_end): f.argtypes = [C.c_void_p, C.c_int]
asked = []
def conv(n, msgs, out, _):
    a = libc.calloc(n, C.sizeof(Resp)); r = C.cast(a, C.POINTER(Resp))
    for i in range(n):
        if msgs[i].contents.style in (1, 2):
            asked.append(1); r[i].resp = libc.strdup(b"facelogin-faux-mot-de-passe")
    out[0] = r; return 0
cb = Conv(CONV(conv), None); h = C.c_void_p()
assert pam.pam_start(sys.argv[1].encode(), sys.argv[2].encode(), C.byref(cb), C.byref(h)) == 0
a = pam.pam_authenticate(h, 0); ac = sc = None
if a == 0: ac, sc = pam.pam_acct_mgmt(h, 0), pam.pam_setcred(h, 0x8)  # REINITIALIZE_CRED
pam.pam_end(h, a)
print(f"  auth={a} compte={ac} setcred={sc} mot_de_passe_demande={bool(asked)}")
want = sys.argv[3]
sys.exit(0 if (want == "visage" and (a, ac, sc) == (0, 0, 0) and not asked) or (want == "refus" and a != 0 and asked) else 1)
