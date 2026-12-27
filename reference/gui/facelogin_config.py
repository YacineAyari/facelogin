#!/usr/bin/python3
"""Reglages de Facelogin. Les actions sensibles passent par pkexec (mot de passe administrateur)."""
import json, math, os, socket, sys, threading, time
import gi
gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
gi.require_foreign("cairo")
from gi.repository import Adw, Gio, GLib, Gtk

CTL, LOCK = "/usr/local/bin/facelogin-ctl", "/usr/local/sbin/facelogin-verrouillage"
BOOT = "/usr/local/sbin/facelogin-connexion"
ROOT = ["pkexec"]
SOCK = "/run/facelogin/socket"
EXT = "facelogin@local"
COLORS = dict(repos=(.55, .58, .64), recherche=(.21, .52, .89), ok=(.15, .64, .41), regard=(.90, .58, .05), echec=(.88, .11, .14))


def ask(cmd):
    try:
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(20)
            s.connect(SOCK)
            s.sendall((json.dumps(dict(cmd=cmd, uid=os.getuid())) + "\n").encode())
            return json.loads(s.makefile(encoding="utf-8").readline())
    except (OSError, ValueError):
        return None


def lock_enabled():
    try:
        return "# >>> facelogin" in open("/etc/pam.d/gdm-password").read()
    except OSError:
        return False


def autologin():
    kf = GLib.KeyFile()
    try:
        kf.load_from_file("/etc/gdm3/custom.conf", GLib.KeyFileFlags.NONE)
        return kf.get_string("daemon", "AutomaticLoginEnable").lower() == "true"
    except GLib.Error:
        return False


class Face(Gtk.DrawingArea):
    """Le meme visage anime que sur l'ecran de verrouillage."""
    def __init__(self, size):
        super().__init__(content_width=size, content_height=size, halign=Gtk.Align.CENTER)
        self.state, self.t0 = "repos", time.monotonic()
        self.set_draw_func(self.draw)
        self.add_tick_callback(self.tick)

    def set_state(self, state):
        self.state, self.t0 = state, time.monotonic()
        self.queue_draw()

    def tick(self, *_):
        if self.state in ("recherche",) or time.monotonic() - self.t0 < 0.6:
            self.queue_draw()
        return True

    def draw(self, _, cr, w, h):
        z, t, st = min(w, h), time.monotonic() - self.t0, self.state
        c, R, rgb = z / 2, z * .42, COLORS[st]
        cr.set_line_cap(1); cr.set_line_width(z * .035)
        cr.set_source_rgba(*rgb, .25); cr.arc(c, c, R, 0, 2 * math.pi); cr.stroke()
        cr.set_source_rgba(*rgb, 1)
        if st == "recherche":
            cr.arc(c, c, R, t * 4.2, t * 4.2 + 1.6 + .6 * math.sin(t * 3)); cr.stroke()
        elif st != "repos":
            cr.arc(c, c, R, -math.pi / 2, -math.pi / 2 + 2 * math.pi * min(t / .35, 1)); cr.stroke()
        look = math.sin(t * 2.4) * z * .05 if st == "recherche" else 0
        for s in (-1, 1):
            x, y, r = c + s * z * .13 + look, c - z * .07, z * .045
            if st == "ok":
                cr.arc(x, y + r, r * 1.3, math.pi, 2 * math.pi); cr.stroke()
            else:
                a, b = (r, 0) if st == "regard" else (0, r)
                cr.move_to(x - a, y - b); cr.line_to(x + a, y + b); cr.stroke()
        y, m = c + z * .11, z * .12
        if st == "ok":
            cr.arc(c, y - z * .04, m, .15 * math.pi, .85 * math.pi)
        else:
            cr.move_to(c - m * .6 + look, y + z * .02); cr.line_to(c + m * .6 + look, y + z * .02)
        cr.stroke()


class GuidedFace(Gtk.DrawingArea):
    """Visage qui suit la tete en direct, comme un miroir. Chaque pose remplit son secteur de l'anneau."""
    ARC = dict(gauche=(math.pi, math.pi / 2), droite=(0, math.pi / 2), haut=(-math.pi / 2, math.pi / 2), bas=(math.pi / 2, math.pi / 2),
               bouge=(-math.pi / 2, 2 * math.pi))
    AIM = dict(gauche=(-1, 0), droite=(1, 0), haut=(0, -1), bas=(0, 1))
    TICKS = 72

    def __init__(self, size):
        super().__init__(content_width=size, content_height=size, halign=Gtk.Align.CENTER)
        self.reset()
        self.set_draw_func(self.draw)
        self.add_tick_callback(self.tick)

    def reset(self):
        self.pose, self.seen, self.end, self.warn = None, False, None, False
        self.goal = dict(turn=0, nod=0, x=0, y=0, zoom=1, face=0, smile=0, green=0, red=0, amber=0, seen=0)
        self.cur, self.fill, self.want = dict(self.goal), {}, {}
        self.last = self.t0 = time.monotonic()

    def feed(self, live):
        clamp = lambda v, m: max(-m, min(m, v))
        if live["pose"] != self.pose:
            if self.pose:
                self.want[self.pose] = 1
            self.pose, self.t0 = live["pose"], time.monotonic()
        self.want[self.pose] = live["got"] / live["need"]
        g, box = self.goal, live["box"]
        g["seen"], g["amber"] = float(bool(box)), float(bool(live["hint"] and box))
        if box:
            g.update(x=clamp(.5 - box[0], .3), y=clamp(box[1] - .5, .3), zoom=1 + clamp((box[2] - .4) * .6, .15))
        if live["turn"] is not None:
            g["turn"] = clamp(live["turn"] / .3, 1.6)
        if live["nod"] is not None:
            g["nod"] = clamp(live["nod"] / 18, 1.6)

    def finish(self, ok):
        self.end = ok
        self.goal.update(turn=0, nod=0, x=0, y=0, zoom=1, amber=0, seen=1, smile=1 if ok else -.6, green=float(ok), red=float(not ok))
        if ok:
            self.want = {k: 1 for k in ("face", *self.want)}

    def tick(self, *_):
        now = time.monotonic()
        dt, self.last = min(now - self.last, .1), now
        k = 1 - math.exp(-dt * 9)
        for n, v in self.goal.items():
            self.cur[n] += (v - self.cur[n]) * k
        for n, v in self.want.items():
            self.fill[n] = self.fill.get(n, 0) + (v - self.fill.get(n, 0)) * k
        if self.get_mapped():
            self.queue_draw()
        return True

    def draw(self, _, cr, w, h):
        z, t, u = min(w, h), time.monotonic() - self.t0, self.cur
        fg = self.get_color()
        base = (fg.red, fg.green, fg.blue)
        mix = lambda a, b, f: tuple(p + (q - p) * f for p, q in zip(a, b))
        blue, green = COLORS["recherche"], (.18, .70, .45)
        ink = mix(mix(mix(base, COLORS["regard"], u["amber"] * .9), green, u["green"]), COLORS["echec"], u["red"])
        c = z / 2
        cr.set_line_cap(1)
        # anneau : chaque secteur correspond a une pose
        done = mix(blue, green, u["green"])
        for i in range(self.TICKS):
            a, lit, active = 2 * math.pi * i / self.TICKS - math.pi / 2, 0, False
            for pose, (mid, width) in self.ARC.items():
                if pose not in self.fill and pose != self.pose:
                    continue
                d = (a - mid + math.pi) % (2 * math.pi) - math.pi
                if width >= 6:
                    lit = max(lit, min(max(self.fill.get(pose, 0) * self.TICKS - i, 0), 1))
                elif abs(d) <= width / 2 + 1e-6:
                    lit = max(lit, min(max((self.fill.get(pose, 0) * (width / 2 + .05) - abs(d)) * 12, 0), 1))
                else:
                    continue
                active = active or pose == self.pose
            pulse = .5 + .5 * math.sin(t * 4)
            alpha = .16 + (.22 * pulse if active and self.end is None else 0)
            r0, r1 = z * .435, z * (.468 + .017 * lit)
            cr.set_line_width(z * .011)
            cr.set_source_rgba(*mix(mix(base, done, lit), COLORS["echec"], u["red"] * .6), alpha + (1 - alpha) * lit)
            cr.move_to(c + math.cos(a) * r0, c + math.sin(a) * r0)
            cr.line_to(c + math.cos(a) * r1, c + math.sin(a) * r1)
            cr.stroke()
        # tete
        see = .35 + .65 * u["seen"]
        hx, hy, R = c + u["x"] * z * .22, c + u["y"] * z * .22, z * .29 * u["zoom"]
        cr.set_line_width(z * .016)
        cr.set_source_rgba(*ink, .06 * see); cr.arc(hx, hy, R, 0, 2 * math.pi); cr.fill()
        cr.set_source_rgba(*ink, .28 * see); cr.arc(hx, hy, R, 0, 2 * math.pi); cr.stroke()
        front = self.fill.get("face", 0)
        if front > .005:
            cr.set_source_rgba(*mix(done, COLORS["echec"], u["red"]), 1)
            cr.arc(hx, hy, R, -math.pi / 2, -math.pi / 2 + 2 * math.pi * front); cr.stroke()
        look = 0 if self.end is not None else math.sin(t * 2.4) * .3 * (1 - u["seen"])
        self.features(cr, hx, hy, R, -u["turn"] * .5 + look, -u["nod"] * .4, u["smile"], ink, see)
        # demonstration : un visage fantome montre le mouvement attendu
        aim = self.AIM.get(self.pose)
        if aim and self.end is None and self.want.get(self.pose, 0) < .3:
            k = .5 - .5 * math.cos(min(t % 2.2, 1.6) / 1.6 * math.pi)
            fade = math.sin(min(t % 2.2, 2.2) / 2.2 * math.pi)
            self.features(cr, hx, hy, R, aim[0] * .5 * k, aim[1] * .4 * k, 0, blue, .45 * fade)
            cr.set_line_width(z * .016)
            cr.set_source_rgba(*blue, .3 + .7 * fade)
            q, s = z * (.355 + .03 * k), z * .022
            x, y = c + aim[0] * q, c + aim[1] * q
            px, py = -aim[1], aim[0]
            cr.move_to(x + px * s * 1.5 - aim[0] * s, y + py * s * 1.5 - aim[1] * s)
            cr.line_to(x, y)
            cr.line_to(x - px * s * 1.5 - aim[0] * s, y - py * s * 1.5 - aim[1] * s)
            cr.stroke()

    @staticmethod
    def features(cr, x, y, R, dx, dy, smile, rgb, alpha):
        cr.set_source_rgba(*rgb, alpha)
        cr.set_line_width(R * .075)
        near = math.cos(dx * 1.1)
        blink = 0.12 if time.monotonic() % 4.3 < .12 else 1
        ex, ey = x + dx * R, y + dy * R - R * .16
        for s in (-1, 1):
            px, r = ex + s * R * .31 * near, R * .11
            if smile > .5:
                cr.arc(px, ey + r, r * 1.25, math.pi, 2 * math.pi)
            else:
                cr.move_to(px, ey - r * blink); cr.line_to(px, ey + r * blink)
            cr.stroke()
        m, my, bend = R * .27 * near, y + dy * R + R * .32, R * .24 * smile
        cr.move_to(ex - m, my)
        cr.curve_to(ex - m * .5, my + bend, ex + m * .5, my + bend, ex + m, my)
        cr.stroke()


class Guide(Gtk.Box):
    """Enregistrement ou amelioration, guide par l'animation."""
    def __init__(self, win):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, spacing=14, valign=Gtk.Align.CENTER,
                         margin_start=24, margin_end=24, margin_top=12, margin_bottom=24)
        self.win, self.running, self.action, self.ok, self.glasses, self.pipe = win, False, "", False, False, None
        self.face = GuidedFace(320)
        self.title = Gtk.Label(wrap=True, justify=Gtk.Justification.CENTER, css_classes=["title-1"], height_request=76)
        self.hint = Gtk.Label(wrap=True, justify=Gtk.Justification.CENTER, css_classes=["dim-label"], height_request=44, valign=Gtk.Align.START)
        self.step = Gtk.Label(css_classes=["caption", "dim-label"])
        row = Gtk.Box(spacing=12, halign=Gtk.Align.CENTER)
        self.back = Gtk.Button(label="Annuler", css_classes=["pill"])
        self.next = Gtk.Button(css_classes=["pill", "suggested-action"])
        self.on_back = self.on_next = lambda: None
        self.back.connect("clicked", lambda *_: self.on_back())
        self.next.connect("clicked", lambda *_: self.on_next())
        row.append(self.back); row.append(self.next)
        for x in (self.face, self.step, self.title, self.hint, row):
            self.append(x)

    def buttons(self, back, on_back, following=None, on_next=None):
        self.on_back, self.on_next = on_back, on_next or (lambda: None)
        self.back.set_visible(bool(back))
        self.back.set_sensitive(True)
        self.back.set_label(back or "")
        self.next.set_visible(bool(following))
        self.next.set_label(following or "")

    def start(self, action, glasses=False):
        self.action, self.glasses, self.running, self.ok = action, glasses, True, False
        self.face.reset()
        self.step.set_text(" ")
        self.buttons(None, lambda: None)
        if self.pipe:  # deja autorise : meme processus, pas de nouveau mot de passe
            try:
                self.title.set_text("Regardez l'écran")
                self.hint.set_text("")
                self.pipe.write_all((action + "\n").encode(), None)
                return
            except GLib.Error:
                self.pipe = None
        self.title.set_text("Mot de passe administrateur")
        self.hint.set_text("Confirmez dans la fenêtre qui s'ouvre, puis regardez l'écran.")
        try:
            p = Gio.Subprocess.new([*ROOT, CTL, action, "--direct"], Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDIN_PIPE)
        except GLib.Error as e:
            return self.finish(False, e.message)
        pipe = self.pipe = p.get_stdin_pipe()
        stream = Gio.DataInputStream.new(p.get_stdout_pipe())

        def line(s, res):
            try:
                raw, _ = s.read_line_finish_utf8(res)
            except GLib.Error:
                raw = None
            if raw is None:
                if self.pipe is pipe:
                    self.pipe = None
                    if self.running:
                        self.finish(False, "")
                return
            if raw.startswith("{") and self.pipe is pipe:
                self.message(json.loads(raw))
            s.read_line_async(GLib.PRIORITY_DEFAULT, None, line)
        stream.read_line_async(GLib.PRIORITY_DEFAULT, None, line)

    def close(self, test=False):
        """Rend l'autorisation administrateur et revient aux reglages."""
        pipe, self.pipe = self.pipe, None
        if pipe:
            try:
                pipe.close(None)
            except GLib.Error:
                pass
        self.win.end_capture(test)

    def message(self, m):
        if "result" in m:
            return self.finish(m["result"]["ok"], m["result"]["reason"])
        if not self.back.get_visible():
            self.buttons("Annuler", self.cancel)
        if "live" in m:
            live = m["live"]
            self.face.feed(live)
            self.step.set_text(("Avec vos lunettes : étape" if self.glasses else "Étape") + f" {live['n'] + 1} sur {live['total']}")
            self.hint.set_text(live["hint"][:1].upper() + live["hint"][1:] if live["hint"] else "" if not live["got"]
                               else "Parfait, continuez" if live["pose"] == "bouge" else "Parfait, ne bougez plus")
        elif not m.get("info", " ").startswith("  "):
            self.title.set_text(m["info"])

    def cancel(self):
        self.back.set_sensitive(False)
        threading.Thread(target=ask, args=("cancel",), daemon=True).start()

    def finish(self, ok, reason):
        self.running, self.ok = False, ok
        if not ok and (not reason or reason.startswith("interrompu")):
            self.win.toast("Visage enregistré, lunettes non ajoutées" if self.glasses else "Annulé, rien n'a été modifié")
            return self.close()
        self.face.finish(ok)
        self.step.set_text(" ")
        if ok and self.action == "enregistrer":
            if not self.win.enrolled:  # premier enregistrement de ce compte
                self.win.set_anim(True)
                self.win.enrolled = True
            return self.ask_glasses()
        if ok:
            return self.done("Lunettes ajoutées" if self.glasses else "Reconnaissance améliorée")
        self.title.set_text("Lunettes non ajoutées" if self.glasses else "Pas tout à fait")
        if self.glasses:
            reason = reason.replace(", rien n'a été modifié", "").split(" : refaites")[0] + ". Votre visage sans lunettes reste enregistré."
        self.hint.set_text(reason[:1].upper() + reason[1:])
        self.buttons("Terminer" if self.glasses else "Fermer", self.close, "Réessayer", lambda: self.start(self.action, self.glasses))

    def ask_glasses(self):
        self.step.set_text("Visage enregistré")
        self.title.set_text("Portez-vous des lunettes ?")
        self.hint.set_text("Si oui, mettez-les maintenant : quelques captures suffisent pour vous reconnaître avec et sans.")
        self.buttons("Non", lambda: self.done("Visage enregistré"), "Oui, je les ai mises", lambda: self.start("ameliorer", True))

    def done(self, title):
        self.step.set_text(" ")
        self.title.set_text(title)
        self.hint.set_text("Vous pouvez faire un essai tout de suite.")
        self.buttons("Terminer", self.close, "Tester", lambda: self.close(True))


class Window(Adw.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title="Facelogin", default_width=560, default_height=760)
        self.busy = self.loading = self.enrolled = False
        self.toasts = Adw.ToastOverlay()
        page = Adw.PreferencesPage()
        view = Adw.ToolbarView(content=self.toasts)
        view.add_top_bar(Adw.HeaderBar())
        self.guide = Guide(self)
        self.stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE, transition_duration=250)
        self.stack.add_named(page, "reglages")
        self.stack.add_named(self.guide, "guide")
        self.toasts.set_child(self.stack)
        self.connect("close-request", self.on_close)
        self.set_content(view)

        top = Adw.PreferencesGroup()
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        self.face = Face(140)
        self.title = Gtk.Label(wrap=True, justify=Gtk.Justification.CENTER, css_classes=["title-2"])
        self.text = Gtk.Label(wrap=True, justify=Gtk.Justification.CENTER, css_classes=["dim-label"])
        self.test = Gtk.Button(label="Tester maintenant", halign=Gtk.Align.CENTER, css_classes=["pill", "suggested-action"])
        self.test.connect("clicked", lambda *_: self.run_test())
        for w in (self.face, self.title, self.text, self.test):
            box.append(w)
        top.add(box)
        page.add(top)

        use = Adw.PreferencesGroup(title="Utilisation", description=f"Réglages du compte {GLib.get_user_name()}, sans effet sur les autres comptes")
        self.lock = Adw.SwitchRow(title="Écran de verrouillage", subtitle="Déverrouiller votre session avec le visage")
        self.lock.connect("notify::active", self.on_lock)
        self.anim = Adw.SwitchRow(title="Animation", subtitle="Afficher le visage animé pendant la reconnaissance")
        self.anim.connect("notify::active", self.on_anim)
        self.boot = Adw.SwitchRow(title="Démarrage et trousseau")
        self.boot.connect("notify::active", self.on_boot)
        for r in (self.lock, self.anim, self.boot):
            use.add(r)
        page.add(use)

        mine = Adw.PreferencesGroup(title="Mon visage")
        self.enroll = self.button_row(mine, "", "Cinq poses guidées par une animation, environ 20 secondes", self.confirm_enroll)
        self.improve = self.button_row(mine, "Améliorer la reconnaissance", "Lunettes, autre éclairage ou autre position : environ 10 secondes", self.confirm_improve)
        self.reset = self.button_row(mine, "Remettre les essais à zéro", "", lambda: self.root([CTL, "deverrouiller"], "Compteur remis à zéro"))
        self.delete = self.button_row(mine, "Supprimer mes données faciales", "Le mot de passe restera votre seul moyen de connexion", self.confirm_delete)
        self.delete.add_css_class("error")
        page.add(mine)

        page.add(Adw.PreferencesGroup(title="Sécurité", description=(
            "Vos deux yeux doivent être ouverts et tournés vers l'écran. Aucune image n'est conservée : seules des "
            "données chiffrées restent sur cet ordinateur.\n\nLa résistance à une photo imprimée n'a pas été testée. "
            "Dans un lieu peu sûr, préférez le mot de passe.")))
        self.refresh()
        GLib.timeout_add_seconds(3, self.refresh)

    def button_row(self, group, title, sub, action):
        row = Adw.ActionRow(title=title, subtitle=sub, activatable=True)
        row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
        row.connect("activated", lambda *_: self.busy or action())
        group.add(row)
        return row

    def toast(self, text):
        self.toasts.add_toast(Adw.Toast(title=text, timeout=4))

    def refresh(self):
        if self.busy:
            return True
        def done(s):
            if self.busy:
                return
            self.loading = True
            on, enrolled = s is not None and s.get("ok"), bool(s and s.get("enrolled"))
            fails, limit = (s.get("fails", 0), s.get("max", 5)) if on else (0, 5)
            if not on:
                self.title.set_text("Service arrêté")
                self.text.set_text("La reconnaissance faciale est indisponible. Votre mot de passe fonctionne normalement.")
            elif not enrolled:
                self.title.set_text("Aucun visage enregistré")
                self.text.set_text("Enregistrez votre visage pour commencer.")
            elif fails >= limit:
                self.title.set_text("Bloqué après trop d'échecs")
                self.text.set_text("Déverrouillez avec votre mot de passe ou remettez les essais à zéro.")
            else:
                self.title.set_text("Prêt")
                self.text.set_text("Regardez l'écran avec les deux yeux pour vous identifier.")
            self.test.set_sensitive(enrolled and fails < limit)
            self.lock.set_sensitive(os.path.exists(LOCK) and enrolled)
            self.lock.set_active(enrolled and lock_enabled() and s.get("lock", True))
            self.enrolled = enrolled
            sh = Gio.Settings.new("org.gnome.shell")
            self.anim.set_active(EXT in sh.get_strv("enabled-extensions") and EXT not in sh.get_strv("disabled-extensions"))
            self.enroll.set_title("Refaire l'enregistrement" if enrolled else "Enregistrer mon visage")
            self.enroll.set_sensitive(bool(on))
            self.improve.set_visible(enrolled)
            self.reset.set_subtitle(f"{fails} échec(s) sur {limit}")
            self.reset.set_sensitive(on and fails > 0)
            self.delete.set_sensitive(enrolled)
            login, secret = bool(s and s.get("login")), bool(s and s.get("secret"))
            self.boot.set_sensitive(os.path.exists(BOOT) and (enrolled or login))
            self.boot.set_active(login)
            self.boot.set_subtitle("⚠ Connexion automatique activée : la session s'ouvre sans visage ni mot de passe" if autologin()
                                   else "Mot de passe demandé" if not login
                                   else "Ouvrir la session et le trousseau avec le visage" if secret
                                   else "Presque prêt : déverrouillez une fois avec votre mot de passe pour le mémoriser")
            self.loading = False
        threading.Thread(target=lambda: GLib.idle_add(done, ask("status")), daemon=True).start()
        return True

    def run_test(self):
        if self.busy:
            return
        self.busy = True
        self.test.set_sensitive(False)
        self.face.set_state("recherche")
        self.title.set_text("Regardez l'écran…")
        self.text.set_text("")
        t0 = time.monotonic()
        def done(r):
            reason = (r or {}).get("reason", "service injoignable")
            ok = bool(r and r["ok"])
            self.face.set_state("ok" if ok else "regard" if "deux yeux" in reason else "echec")
            self.title.set_text("C'est bien vous !" if ok else "Non reconnu")
            self.text.set_text(f"Reconnu en {time.monotonic() - t0:.1f} s".replace(".", ",") if ok else reason[:1].upper() + reason[1:])
            GLib.timeout_add(3000, self.release)
        threading.Thread(target=lambda: GLib.idle_add(done, ask("verify")), daemon=True).start()

    def release(self):
        self.busy = False
        self.face.set_state("repos")
        self.refresh()
        return False

    def root(self, cmd, message):
        self.busy = True
        def done(p, res):
            _, out, err = p.communicate_utf8_finish(res)
            code = p.get_exit_status() if p.get_if_exited() else 1
            self.toast(message if code == 0 else "Annulé" if code in (126, 127) else (out or err or "Échec").strip()[:120])
            self.release()
        try:
            Gio.Subprocess.new(["pkexec", *cmd], Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE).communicate_utf8_async(None, None, done)
        except GLib.Error as e:
            self.toast(e.message)
            self.release()

    def on_lock(self, *_):
        if self.loading or self.busy:
            return
        if self.lock.get_active():
            return self.root([LOCK, "compte-activer"], "Visage activé pour votre compte")
        self.busy = True
        def done(r):
            self.toast("Visage désactivé pour votre compte" if r and r["ok"] else "Échec : service injoignable")
            self.release()
        threading.Thread(target=lambda: GLib.idle_add(done, ask("lock-off")), daemon=True).start()

    def on_boot(self, *_):
        if self.loading or self.busy:
            return
        if not self.boot.get_active():
            return self.root([BOOT, "desactiver"], "Mot de passe mémorisé effacé")
        self.busy = True
        d = Adw.AlertDialog(heading="Ouvrir la session avec le visage ?", body=(
            "Votre mot de passe sera mémorisé, chiffré avec la puce TPM, pour ouvrir aussi le trousseau. Le disque n'étant "
            "pas chiffré, une personne ayant l'ordinateur en main pourrait peut-être le récupérer."))
        d.add_response("non", "Annuler")
        d.add_response("oui", "Activer")
        d.set_response_appearance("oui", Adw.ResponseAppearance.SUGGESTED)
        d.connect("response", lambda _, r: self.root([BOOT, "activer"], "Déverrouillez une fois avec votre mot de passe") if r == "oui" else self.release())
        d.present(self)

    def on_anim(self, *_):
        if self.loading:
            return
        self.set_anim(self.anim.get_active())

    @staticmethod
    def set_anim(on):
        s = Gio.Settings.new("org.gnome.shell")
        cur = [x for x in s.get_strv("enabled-extensions") if x != EXT]
        s.set_strv("enabled-extensions", cur + [EXT] if on else cur)
        if on:
            s.set_strv("disabled-extensions", [x for x in s.get_strv("disabled-extensions") if x != EXT])

    def confirm(self, title, body, label, action, danger=False):
        d = Adw.AlertDialog(heading=title, body=body)
        d.add_response("non", "Annuler")
        d.add_response("oui", label)
        d.set_response_appearance("oui", Adw.ResponseAppearance.DESTRUCTIVE if danger else Adw.ResponseAppearance.SUGGESTED)
        d.connect("response", lambda _, r: r == "oui" and action())
        d.present(self)

    def confirm_delete(self):
        self.confirm("Supprimer vos données faciales ?", "Vous devrez refaire l'enregistrement pour utiliser à nouveau votre visage.",
                     "Supprimer", lambda: self.root([CTL, "supprimer"], "Données faciales supprimées"), True)

    def confirm_enroll(self):
        self.confirm("Enregistrer votre visage", "Placez-vous à 40-60 cm de l'écran et suivez l'animation. Si vous portez des lunettes, "
                     "retirez-les : elles seront ajoutées juste après. L'enregistrement actuel n'est remplacé qu'à la fin, si tout s'est bien passé.", "Commencer", lambda: self.capture("enregistrer"))

    def confirm_improve(self):
        self.confirm("Améliorer la reconnaissance", "Installez-vous comme lorsque la reconnaissance a du mal : avec vos lunettes, dans cet "
                     "éclairage ou à cette place. Les nouvelles captures s'ajoutent à votre enregistrement.", "Commencer", lambda: self.capture("ameliorer"))

    def capture(self, action):
        self.busy = True
        self.guide.start(action)
        self.stack.set_visible_child(self.guide)

    def end_capture(self, test=False):
        self.stack.set_visible_child_name("reglages")
        self.release()
        if test:
            self.run_test()

    def on_close(self, *_):
        if self.guide.running:
            ask("cancel")
        return False


class App(Adw.Application):
    def __init__(self):
        super().__init__(application_id="local.facelogin.Config")

    def do_activate(self):
        (self.get_active_window() or Window(self)).present()


if __name__ == "__main__":
    sys.exit(App().run(sys.argv))
