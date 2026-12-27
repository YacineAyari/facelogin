// Essai automatique dans une session GNOME isolee, sans authentification reelle (voir lancer.sh).
import Gio from 'gi://Gio'; import GLib from 'gi://GLib'; import Shell from 'gi://Shell'; import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js'; import {UnlockDialog} from 'resource:///org/gnome/shell/ui/unlockDialog.js'; import {ShellUserVerifier} from 'resource:///org/gnome/shell/gdm/util.js';
const OUT = GLib.getenv('ESSAI_OUT'), FILE = GLib.getenv('FACELOGIN_ETAT'), log2 = m => console.log('ESSAI ' + m);
const wait = ms => new Promise(r => GLib.timeout_add(0, ms, () => { r(); return false; }));
const shot = n => new Promise((ok, no) => { const f = Gio.File.new_for_path(`${OUT}/${n}.png`).replace(null, false, 0, null); new Shell.Screenshot().screenshot(false, f, (o, r) => { try { o.screenshot_finish(r); f.close(null); ok(); } catch (e) { no(e); } }); });
const put = (etat, uid = 1000) => { GLib.file_set_contents(`${FILE}.tmp`, JSON.stringify({etat, uid, t: Date.now() / 1000})); Gio.File.new_for_path(`${FILE}.tmp`).move(Gio.File.new_for_path(FILE), 1, null, null); };
export default class { enable() { this.go().catch(e => log2('ECHEC ' + e + e.stack)).finally(() => { log2('FIN'); global.context.terminate(); }); } disable() {}
  async go() { await wait(1500); const anim = St.Settings.get(); log2(`info : animations ${anim.enable_animations}`); if (!anim.enable_animations) anim.uninhibit_animations();  // coupees sans carte graphique
    Main.overview.hide?.(); await wait(400); let begins = []; ShellUserVerifier.prototype.begin = function (u) { begins.push(u); };
    let got = 0; const srv = new Gio.SocketService(); srv.add_address(Gio.UnixSocketAddress.new(GLib.getenv('FACELOGIN_SOCKET')), 1, 0, null);
    srv.connect('incoming', (_, c) => { c.get_input_stream().read_bytes_async(200, 0, null, () => { got++; c.close(null); }); return true; }); srv.start();
    const x = Main.extensionManager.lookup('facelogin@local').stateObj, gdm = Main.sessionMode.isGreeter; let p, d;
    if (gdm) { d = Main.screenShield._dialog; p = d._authPrompt; d._resetGreeterProxy = d._ensureGreeterProxy = () => {};  // GNOME 46, GNOME 50
      d._user = {get_user_name: () => 'essai', is_loaded: true}; p.setUser = () => {}; p.begin({userName: 'essai'}); }
    else { const g = new St.Widget({width: 1280, height: 800}); Main.uiGroup.add_child(g); d = new UnlockDialog(g); if (!d.get_parent()) g.add_child(d); d.set_size(1280, 800); d.show(); d._showPrompt(); p = d._authPrompt; }
    const ck = (n, v) => log2((v ? 'ok     ' : 'ECHEC  ') + n), B = () => x._face._button, vis = () => B().visible && B().reactive, y = () => Math.round(p._entry.get_transformed_position()[1]);
    put('recherche'); await wait(700); if (gdm) d._userSelectionBox?.hide(); const y0 = y(); ck('recherche, pas de bouton', x._face.state === 'recherche' && !vis());
    await shot('recherche'); p.addCharacter('a'); await wait(150); put('annule'); await wait(800); ck('frappe : recherche arretee, bouton affiche', got === 1 && vis() && x._face.state === null); ck('champ immobile', y() === y0); await shot('bouton');
    p.verificationStatus = 5; let n = begins.length; B().emit('clicked', 1); await wait(100); ck('mot de passe en verification : clic ignore', begins.length === n && vis()); p.verificationStatus = 1;
    B().emit('clicked', 1); await wait(250); ck('clic : relance pour le meme utilisateur', begins.length === n + 1 && begins.at(-1) === begins[0]); ck('champ vide et bouton masque', p._entry.text === '' && !vis());
    put('recherche'); await wait(400); ck('recherche repartie, champ utilisable', x._face.state === 'recherche' && p._entry.reactive && !vis()); ck('aucune interruption parasite', got === 1);
    n = got; put('cadre_bas'); await wait(500); ck('consigne de cadrage, recherche en cours', x._face.state === 'cadre_bas' && x._face._label.text.includes('bas') && x._scanning === 1000 && !vis()); await shot('cadre'); put('recherche'); await wait(200); ck('pas d\'interruption', got === n);
    put('absent'); await wait(3300); ck('fin sans visage : bouton', vis());
    B().emit('clicked', 1); await wait(3500); ck('service muet : le bouton revient', vis());
    put('bloque'); await wait(5000); ck('trop d\'essais : pas de bouton', !vis()); put('recherche'); await wait(200); put('ok'); await wait(3200); ck('reconnu : pas de bouton', !vis());
    put('recherche'); await wait(300); put('ok'); await wait(30); const V = p._userVerifier; let cleared = 0, opened = 0; const c0 = V.clear.bind(V); V.clear = () => { cleared++; c0(); };
    n = begins.length; const t = GLib.get_monotonic_time(); p.finish(() => { opened = (GLib.get_monotonic_time() - t) / 1000; }); ck('GDM detache immediatement', cleared === 1 && !opened);
    await wait(450); await shot('sourire'); ck('toujours vert a 0,5 s', x._face.state === 'ok' && x._face._cur.tint > 0.95 && x._face._cur.smile > 0.95 && !opened);
    await wait(700); ck(`ouverture une seule fois apres ${Math.round(opened)} ms`, opened > 700 && opened < 900); ck('aucune nouvelle identification', begins.length === n);
    put('recherche'); await wait(200); x._cancelScan(); let direct = false; p.finish(() => { direct = true; }); ck('mot de passe : aucun delai', direct); } }
