// Ajoute, sous le champ du mot de passe, un visage qui suit l'etat publie par le service facelogin.
// Purement visuel : n'intervient jamais dans l'authentification.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {AuthPrompt, AuthPromptStatus, BeginRequestType} from 'resource:///org/gnome/shell/gdm/authPrompt.js';
import {Extension, InjectionManager} from 'resource:///org/gnome/shell/extensions/extension.js';

const FILE = GLib.getenv('FACELOGIN_ETAT') ?? '/run/facelogin/etat';
const SOCKET = GLib.getenv('FACELOGIN_SOCKET') ?? '/run/facelogin/socket';
const SIZE = 60;
const SUCCESS_MS = 750;  // laisse voir le sourire avant l'ouverture

// tint : 0 = couleur du texte de GNOME, 1 = couleur de l'etat
const FRAMING = {ring: 0.28, smile: 0, open: 1, tint: 1, color: [1, 0.80, 0.42], hold: 65000};
const STATES = {
    recherche: {text: 'Regardez l\'écran', ring: 0.28, smile: 0, open: 1, tint: 0, color: [1, 1, 1], hold: 65000,
        later: 'Regardez l\'écran ou tapez votre mot de passe'},
    ok: {text: 'Bonjour', ring: 1, smile: 1, open: 1, tint: 1, color: [0.45, 0.90, 0.62], hold: 2500},
    regard: {text: 'Ouvrez les deux yeux, face à l\'écran', ring: 1, smile: 0, open: 0.12, tint: 1, color: [1, 0.80, 0.42], hold: 65000},
    cadre_bas: {...FRAMING, text: 'Inclinez l\'écran vers le bas'},
    cadre_haut: {...FRAMING, text: 'Inclinez l\'écran vers le haut'},
    cadre_centre: {...FRAMING, text: 'Recentrez-vous'},
    cadre_pres: {...FRAMING, text: 'Approchez-vous'},
    echec: {text: 'Visage non reconnu', ring: 1, smile: -0.7, open: 1, tint: 1, color: [1, 0.58, 0.55], hold: 3000},
    cache: {text: 'Caméra masquée, tapez votre mot de passe', ring: 0, smile: 0, open: 0.1, tint: 0, color: [1, 1, 1], hold: 3500},
    bloque: {text: 'Trop d\'essais, tapez votre mot de passe', ring: 0, smile: 0, open: 1, tint: 0, color: [1, 1, 1], hold: 4000},
    absent: {text: 'Tapez votre mot de passe', ring: 0, smile: 0, open: 1, tint: 0, color: [1, 1, 1], hold: 2500},
};

// Petit visage fixe du bouton : cadre a quatre coins, deux yeux et un sourire.
function drawGlyph(area) {
    const cr = area.get_context(), [z] = area.get_surface_size(), fg = area.get_theme_node().get_foreground_color();
    try {
        cr.setSourceRGBA(fg.red / 255, fg.green / 255, fg.blue / 255, fg.alpha / 255);
        cr.setLineWidth(z * 0.08);
        cr.setLineCap(1);
        const m = z * 0.08, r = z * 0.2, l = z * 0.12;
        for (let i = 0; i < 4; i++) {
            cr.save();
            cr.translate(z / 2, z / 2);
            cr.rotate(i * Math.PI / 2);
            cr.translate(-z / 2, -z / 2);
            cr.moveTo(m, m + r + l);
            cr.lineTo(m, m + r);
            cr.arc(m + r, m + r, r, Math.PI, 1.5 * Math.PI);
            cr.lineTo(m + r + l, m);
            cr.stroke();
            cr.restore();
        }
        for (const x of [0.37, 0.63]) {
            cr.moveTo(z * x, z * 0.38);
            cr.lineTo(z * x, z * 0.46);
            cr.stroke();
        }
        cr.arc(z / 2, z * 0.54, z * 0.16, 0.18 * Math.PI, 0.82 * Math.PI);
        cr.stroke();
    } finally {
        cr.$dispose();
    }
}

const FaceIndicator = GObject.registerClass({
    Signals: {'retry': {}},
}, class FaceIndicator extends St.Widget {
    _init() {
        super._init({layout_manager: new Clutter.BinLayout(), x_expand: true, x_align: Clutter.ActorAlign.CENTER});
        const column = new St.BoxLayout({style_class: 'facelogin', x_expand: true,
            x_align: Clutter.ActorAlign.CENTER});
        column.layout_manager.orientation = Clutter.Orientation.VERTICAL;  // valable pour GNOME 46 et 50
        // Le bouton occupe la place de l'animation : l'un ou l'autre est visible, jamais les deux.
        const glyph = new St.DrawingArea({style_class: 'facelogin-glyphe', y_align: Clutter.ActorAlign.CENTER});
        glyph.connect('repaint', drawGlyph);
        const content = new St.BoxLayout({style_class: 'facelogin-bouton-contenu'});
        content.add_child(glyph);
        content.add_child(new St.Label({text: 'Utiliser mon visage', y_align: Clutter.ActorAlign.CENTER}));
        this._button = new St.Button({style_class: 'facelogin-bouton', child: content, visible: false, opacity: 0,
            can_focus: true, accessible_name: 'Relancer la reconnaissance faciale',
            x_align: Clutter.ActorAlign.CENTER, y_align: Clutter.ActorAlign.CENTER});
        this._button.connect('clicked', () => this.emit('retry'));
        this.state = null;
        this._cur = {ring: 0, smile: 0, open: 1, tint: 0, color: [1, 1, 1], look: 0};
        this._area = new St.DrawingArea({width: SIZE, height: SIZE, opacity: 0, x_align: Clutter.ActorAlign.CENTER});
        this._area.set_pivot_point(0.5, 0.5);
        this._area.connect('repaint', a => this._paint(a));
        // L'espace insecable garde la hauteur : le champ du mot de passe ne bouge jamais.
        this._label = new St.Label({style_class: 'facelogin-texte', text: '\u00a0', opacity: 0, x_align: Clutter.ActorAlign.CENTER});
        column.add_child(this._area);
        column.add_child(this._label);
        this.add_child(column);
        this.add_child(this._button);
        this.connect('destroy', () => this._stop());
    }

    _stop() {
        for (const k of ['_tick', '_timeout', '_later', '_wait']) {
            if (this[k])
                GLib.source_remove(this[k]);
            this[k] = 0;
        }
    }

    offer_retry() {
        if (this._button.visible && this._button.reactive)
            return;
        this._button.remove_all_transitions();
        this._button.reactive = this._button.visible = true;
        this._button.ease({opacity: 255, duration: 250, mode: Clutter.AnimationMode.EASE_OUT_QUAD});
    }

    hide_retry() {
        this._button.reactive = false;
        this._button.remove_all_transitions();
        this._button.ease({opacity: 0, duration: 150, onStopped: done => {
            if (done)
                this._button.visible = false;
        }});
    }

    // Si le service ne repond pas apres un clic, le bouton revient.
    wait_state() {
        this.hide_retry();
        this._stop();
        this._wait = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 3000, () => {
            this._wait = 0;
            if (!this.state)
                this.offer_retry();
            return GLib.SOURCE_REMOVE;
        });
    }

    show_state(state) {
        this.hide_retry();
        const first = !this.state, now = GLib.get_monotonic_time();
        this._stop();
        this.state = state;
        this._t0 = this._prev = now;
        if (first)
            this._cur.ring = 0;
        this._area.remove_all_transitions();
        this._area.translation_x = 0;
        this._area.ease({opacity: 255, duration: 250, mode: Clutter.AnimationMode.EASE_OUT_QUAD});
        this._label.remove_all_transitions();
        this._label.opacity = 0;
        this._label.text = STATES[state].text;
        this._label.ease({opacity: 215, duration: 250, mode: Clutter.AnimationMode.EASE_OUT_QUAD});
        if (St.Settings.get().enable_animations) {
            if (state === 'ok') {
                this._area.set_scale(0.9, 0.9);
                this._area.ease({scale_x: 1, scale_y: 1, duration: 380, mode: Clutter.AnimationMode.EASE_OUT_BACK});
            } else if (state === 'echec') {
                this._area.translation_x = -7;
                this._area.ease_property('translation-x', 0, {duration: 550, mode: Clutter.AnimationMode.EASE_OUT_ELASTIC});
            }
        }
        this._tick = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 16, () => {
            this._area.queue_repaint();
            return GLib.SOURCE_CONTINUE;
        });
        if (STATES[state].later) {
            this._later = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 5, () => {
                this._later = 0;
                this._label.ease({opacity: 0, duration: 250, onComplete: () => {
                    if (this.state === state)
                        this._label.text = STATES[state].later;
                    this._label.ease({opacity: 215, duration: 250});
                }});
                return GLib.SOURCE_REMOVE;
            });
        }
        this._timeout = GLib.timeout_add(GLib.PRIORITY_DEFAULT, STATES[state].hold, () => {
            this._timeout = 0;
            this.fade();
            return GLib.SOURCE_REMOVE;
        });
    }

    fade() {
        this._label.ease({opacity: 0, duration: 350, mode: Clutter.AnimationMode.EASE_OUT_QUAD});
        this._area.ease({opacity: 0, duration: 350, mode: Clutter.AnimationMode.EASE_OUT_QUAD, onStopped: done => {
            if (done) {
                const last = this.state;
                this._stop();
                this.state = null;
                if (last && last !== 'ok' && last !== 'bloque')
                    this.offer_retry();
            }
        }});
    }

    _paint(area) {
        const cr = area.get_context(), [z] = area.get_surface_size();
        try {
            if (this.state)
                this._draw(cr, z, area.get_theme_node().get_foreground_color());
        } finally {
            cr.$dispose();
        }
    }

    _draw(cr, z, fg) {
        const now = GLib.get_monotonic_time(), t = (now - this._t0) / 1e6, target = STATES[this.state], v = this._cur;
        const k = 1 - Math.exp(-(now - this._prev) / 1e6 * 11);
        this._prev = now;
        const scan = this.state === 'recherche' || !!this.state?.startsWith('cadre_');
        for (const n of ['ring', 'smile', 'open', 'tint'])
            v[n] += (target[n] - v[n]) * k;
        v.color = v.color.map((c, i) => c + (target.color[i] - c) * k);
        v.look += ((scan ? Math.sin(t * 2.6) : 0) - v.look) * k;
        const base = [fg.red / 255, fg.green / 255, fg.blue / 255];
        const [r, g, b] = base.map((c, i) => c + (v.color[i] - c) * v.tint);
        const c = z / 2, R = z * 0.45, w = z * 0.042;

        cr.setLineCap(1);
        cr.setLineWidth(w);
        cr.setSourceRGBA(r, g, b, 0.18);
        cr.arc(c, c, R, 0, 2 * Math.PI);
        cr.stroke();
        // L'arc tourne pendant la recherche puis se referme en cercle ; sa traine s'estompe.
        if (scan)
            this._angle = t * 5 - Math.PI / 2;
        const a0 = this._angle ?? -Math.PI / 2, len = 2 * Math.PI * v.ring, steps = 24;
        cr.setLineCap(0);
        for (let i = 0; i < steps && len > 0.02; i++) {
            const fade = 1 - (1 - i / steps) * (1 - v.ring) * 1.25;
            cr.setSourceRGBA(r, g, b, Math.max(fade, 0) * 0.95);
            cr.arc(c, c, R, a0 + len * i / steps, a0 + len * (i + 1) / steps + 0.015);
            cr.stroke();
        }
        cr.setLineCap(1);
        cr.setSourceRGBA(r, g, b, 0.95);

        const dx = z * 0.135, ey = c - z * 0.075, off = v.look * z * 0.045, happy = Math.max(v.smile, 0);
        const blink = scan && t % 1.9 > 1.78 ? 0.15 : 1;
        for (const s of [-1, 1]) {
            const x = c + s * dx + off;
            if (happy > 0.5) {
                cr.moveTo(x - z * 0.05, ey + z * 0.02);
                cr.curveTo(x - z * 0.03, ey - z * 0.045 * happy, x + z * 0.03, ey - z * 0.045 * happy, x + z * 0.05, ey + z * 0.02);
            } else if (v.open < 0.4) {
                cr.moveTo(x - z * 0.045, ey);
                cr.lineTo(x + z * 0.045, ey);
            } else {
                const h = z * 0.042 * Math.max(v.open * blink, 0.05);
                cr.moveTo(x, ey - h);
                cr.lineTo(x, ey + h);
            }
            cr.stroke();
        }
        const my = c + z * 0.13, mw = z * (0.085 + 0.045 * happy), bend = z * 0.085 * v.smile;
        cr.moveTo(c - mw + off * 0.6, my - bend * 0.35);
        cr.curveTo(c - mw * 0.4 + off * 0.6, my + bend, c + mw * 0.4 + off * 0.6, my + bend, c + mw + off * 0.6, my - bend * 0.35);
        cr.stroke();
    }
});

export default class FaceloginExtension extends Extension {
    enable() {
        // 'unlock-dialog' est necessaire : l'animation n'a de sens que sur l'ecran de verrouillage.
        this._uid = Number(new Gio.Credentials().get_unix_user());
        this._last = 0;
        this._face = null;
        this._prompt = null;
        this._scanning = 0;
        const ext = this;
        this._injections = new InjectionManager();
        // begin() est appele a chaque demande d'identification, au verrouillage comme a la connexion.
        this._injections.overrideMethod(AuthPrompt.prototype, 'begin', original => function (params) {
            ext._attach(this);
            return original.call(this, params);
        });
        this._injections.overrideMethod(AuthPrompt.prototype, 'reset', original => function (params) {
            if (this === ext._prompt)
                ext._cancelScan();
            return original.call(this, params);
        });
        this._injections.overrideMethod(AuthPrompt.prototype, 'finish', original => function (onComplete) {
            let smile = false;
            try {
                ext._read();
                smile = ext._face?.state === 'ok' && St.Settings.get().enable_animations;
            } catch (e) {
                logError(e, 'facelogin');
            }
            // L'original est appele sans attendre : il se detache de GDM, qui sinon relancerait une identification.
            // Seule l'ouverture est retardee, et ce delai n'est volontairement jamais annule.
            original.call(this, smile ? () => GLib.timeout_add(GLib.PRIORITY_HIGH, SUCCESS_MS, () => {
                onComplete();
                return GLib.SOURCE_REMOVE;
            }) : onComplete);
        });
        this._monitor = Gio.File.new_for_path(FILE).monitor_file(Gio.FileMonitorFlags.WATCH_MOVES, null);
        this._monitor.set_rate_limit(50);
        this._monitor.connectObject('changed', () => this._read(), this);
        if (Main.screenShield?._dialog?._authPrompt)
            this._attach(Main.screenShield._dialog._authPrompt);
    }

    disable() {
        this._injections?.clear();
        this._injections = null;
        this._monitor?.disconnectObject(this);
        this._monitor?.cancel();
        this._monitor = null;
        this._face?.destroy();
        this._face = null;
    }

    _attach(prompt) {
        try {
            if (!prompt?._mainBox || (this._face && this._prompt === prompt))
                return;
            this._face?.destroy();
            const face = new FaceIndicator();
            face.connect('retry', () => this._retry());
            face.connect('destroy', () => {
                if (this._face === face) {
                    this._cancelScan();
                    this._face = this._prompt = null;
                }
            });
            // Taper rend la main au mot de passe immediatement.
            for (const entry of [prompt._passwordEntry, prompt._textEntry])
                entry.clutter_text.connectObject('text-changed', t => t.text && this._cancelScan(), face);
            // GNOME 46 : _mainBox est dans le bloc lui-meme ; GNOME 50 : dans un conteneur intermediaire.
            prompt._mainBox.get_parent().insert_child_above(face, prompt._mainBox);
            this._face = face;
            this._prompt = prompt;
        } catch (e) {
            logError(e, 'facelogin');  // sans animation, l'ecran de verrouillage reste normal
        }
    }

    _read() {
        let d;
        try {
            d = JSON.parse(new TextDecoder().decode(GLib.file_get_contents(FILE)[1]));
        } catch {
            return;
        }
        if (!this._face || (!Main.sessionMode.isGreeter && d.uid !== this._uid) || d.t === this._last ||
            Math.abs(Date.now() / 1000 - d.t) > 10)
            return;
        this._last = d.t;
        const searching = d.etat === 'recherche' || d.etat === 'regard' || d.etat.startsWith('cadre_');
        const starting = searching && !this._scanning;
        this._scanning = searching ? d.uid : 0;
        if (starting)
            this._startScan();
        if (searching && !this._scanning)
            return;
        if (Object.hasOwn(STATES, d.etat))
            this._face.show_state(d.etat);
        else
            this._face.fade();
    }

    _retry() {
        const p = this._prompt;
        // Ne jamais interrompre un mot de passe en cours de verification.
        if (!p || this._scanning || p.verificationStatus === AuthPromptStatus.VERIFICATION_IN_PROGRESS ||
            p.verificationStatus === AuthPromptStatus.VERIFICATION_SUCCEEDED)
            return;
        this._face.wait_state();
        p.reset({beginRequestType: BeginRequestType.REUSE_USERNAME});
    }

    _startScan() {
        const p = this._prompt;
        try {
            if (p._entry.text || p._preemptiveAnswer) {  // deja en train de taper
                this._cancelScan();
                return;
            }
            // A la connexion, GDM n'afficherait le bloc et le champ qu'apres la recherche.
            if (Main.sessionMode.isGreeter)
                p.get_parent()?._showPrompt?.();
            p.updateSensitivity(true);
        } catch (e) {
            logError(e, 'facelogin');
        }
    }

    _cancelScan() {
        const uid = this._scanning;
        if (!uid)
            return;
        this._scanning = 0;
        this._face?.fade();
        new Gio.SocketClient().connect_async(Gio.UnixSocketAddress.new(SOCKET), null, (client, res) => {
            try {
                const c = client.connect_finish(res);
                c.get_output_stream().write_bytes(new TextEncoder().encode(`${JSON.stringify({cmd: 'cancel', uid})}\n`), null);
                c.close(null);
            } catch (e) {
                logError(e, 'facelogin');
            }
        });
    }
}
