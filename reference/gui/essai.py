"""Essai de l'interface avec un faux service ; enregistre des captures dans ESSAI_OUT."""
import os, sys, time
H = os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0, H); sys.dont_write_bytecode = True
import facelogin_config as g
from gi.repository import GLib, Gtk, Adw, Graphene
OUT = os.environ["ESSAI_OUT"]; asked = []
g.ROOT, g.CTL = [], H + "/../../gui/essai/faux-ctl"
def ask(c): asked.append(c); time.sleep(.05); return dict(ok=True, enrolled=True, fails=0, max=5, login=True, secret=True, lock=True)
g.ask = ask
if os.environ.get("SOMBRE"): Adw.StyleManager.get_default().set_color_scheme(Adw.ColorScheme.FORCE_DARK)
PT = {}
def shot(w, n):
    pt = PT.setdefault(w, None) or Gtk.WidgetPaintable.new(w); s = Gtk.Snapshot(); W, HH = w.get_width(), w.get_height(); pt.snapshot(s, W, HH)
    node = s.to_node()
    if not node: print("ESSAI info : capture vide", n); return
    w.get_native().get_renderer().render_texture(node, None).save_to_png(f"{OUT}/{n}.png")
bad = []
def ck(n, v): print("ESSAI", "ok    " if v else "ECHEC ", n, flush=True)
faux = lambda x: open(OUT + "/faux", "w").write(x); faux("")
runs = lambda: open(OUT + "/lancements").read()
def run(app):
    w = app.get_active_window(); G = w.guide; PT[w] = Gtk.WidgetPaintable.new(w)  # suivi des le debut : sinon vide avec GTK recent
    def end():
        for _ in range(60):
            if not G.running: break
            yield 100
        yield 700
    yield 900; ck("ligne Ameliorer visible", w.improve.get_visible())
    g.lock_enabled = lambda: True; w.refresh(); yield 200; ck("verrouillage actif", w.lock.get_active()); w.lock.set_active(False); yield 300; ck("desactiver ne vise que ce compte, sans mot de passe", "lock-off" in asked and not w.busy)
    w.capture("enregistrer"); yield 300; ck("vue guidee, reglages bloques", w.stack.get_visible_child() is G and w.busy)
    yield 900; ck("etape 2", "2 sur 5" in G.step.get_text() and "GAUCHE" in G.title.get_text()); yield 300; shot(w, "gauche"); ck("le visage se tourne a gauche", G.face.cur["turn"] > .1)
    G.on_back(); yield 200; ck("annuler previent le service", "cancel" in asked)
    yield from end(); shot(w, "question"); ck("question lunettes, anneau rempli", "lunettes" in G.title.get_text() and G.ok and min(G.face.fill.values()) > .95 and len(G.face.fill) == 5 and w.busy)
    faux("trop différent de l'enregistrement : refaites l'enregistrement complet"); G.next.emit("clicked"); yield 400; shot(w, "lunettes"); ck("etape lunettes", "Avec vos lunettes" in G.step.get_text())
    yield from end(); shot(w, "lunettes_echec"); ck("echec lunettes explique", "reste enregistré" in G.hint.get_text() and "refaites" not in G.hint.get_text() and G.next.get_label() == "Réessayer")
    faux(""); G.next.emit("clicked"); yield 300; yield from end(); shot(w, "lunettes_ok"); ck("lunettes ajoutees", G.title.get_text() == "Lunettes ajoutées")
    ck("un seul mot de passe pour tout", runs() == "x"); G.next.emit("clicked"); yield 500; ck("Tester lance l'essai", w.stack.get_visible_child_name() == "reglages" and w.title.get_text() == "C'est bien vous !"); ck("autorisation rendue", runs() == "x-" and G.pipe is None)
    yield 3200; ck("reglages debloques", not w.busy)
    w.capture("enregistrer"); yield 300; yield from end(); G.back.emit("clicked"); yield 100; ck("Non : ecran final", G.title.get_text() == "Visage enregistré" and G.next.get_label() == "Tester"); G.back.emit("clicked"); yield 400; ck("Terminer", not w.busy and runs() == "x-x-")
    w.capture("ameliorer"); yield 300; yield from end(); ck("amelioration seule", G.title.get_text() == "Reconnaissance améliorée"); G.back.emit("clicked"); yield 300
    faux("pose non captée, rien n'a été modifié"); w.capture("enregistrer"); yield 300; yield from end(); ck("echec explique", G.next.get_label() == "Réessayer" and "rien n'a été modifié" in G.hint.get_text())
    faux("interrompu, rien n'a été modifié"); G.next.emit("clicked"); yield 300; yield from end(); ck("annulation : retour aux reglages", w.stack.get_visible_child_name() == "reglages" and not w.busy)
    g.ROOT[:] = ["/bin/false"]; w.capture("enregistrer"); yield 500; ck("mot de passe refuse : retour aux reglages", not w.busy and not G.running)
def step(it, app):
    try: d = next(it)
    except StopIteration: print("ESSAI FIN"); app.quit(); return False
    except Exception as e: print("ESSAI ECHEC", repr(e)); app.quit(); return False
    GLib.timeout_add(d, step, it, app); return False
app = g.App(); app.set_application_id("local.facelogin.Essai"); app.connect_after("activate", lambda a: GLib.timeout_add(100, step, run(a), a)); app.run([])
