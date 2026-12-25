// The game's interface, sound files and saves on the page (ui.rs, soundfile.rs, saves.rs; decision 0036).
// Rust owns all state and sends JSON when something changed; the page answers with small text events.
// Text only ever goes through textContent: names typed by players or loaded from saves cannot become markup.

const input = () => window.__weInput || { touch: false };
const canvas = () => document.getElementById('we') || document.querySelector('canvas');

// ---------------------------------------------------------------- interface
const CSS = `
#we-ui{position:fixed;inset:0;z-index:3;pointer-events:none;color:#eef2f6;font:16px/1.35 system-ui,-apple-system,sans-serif;
 padding:max(14px,env(safe-area-inset-top)) max(16px,env(safe-area-inset-right)) max(14px,env(safe-area-inset-bottom)) max(16px,env(safe-area-inset-left))}
#we-ui *{box-sizing:border-box}
.we-corner{position:absolute;display:flex;flex-direction:column;gap:8px;max-width:min(46vw,460px)}
.we-top-left,.we-left,.we-bottom-left{left:max(16px,env(safe-area-inset-left));align-items:flex-start;text-align:left}
.we-top-right,.we-right,.we-bottom-right{right:max(16px,env(safe-area-inset-right));align-items:flex-end;text-align:right}
.we-top,.we-center,.we-bottom{left:50%;transform:translateX(-50%);align-items:center;text-align:center;width:max-content;max-width:min(80vw,640px)}
.we-top-left,.we-top,.we-top-right{top:max(14px,env(safe-area-inset-top))}
.we-bottom-left,.we-bottom,.we-bottom-right{bottom:max(18px,env(safe-area-inset-bottom))}
.we-left,.we-right{top:50%;transform:translateY(-50%)}
.we-center{top:50%;transform:translate(-50%,-50%)}
.we-label{white-space:pre-wrap;text-shadow:0 1px 3px rgba(0,0,0,.85),0 0 1px #000}
.we-toast{background:rgba(8,10,14,.72);border-radius:8px;padding:8px 14px}
.we-bar{width:min(200px,34vw)}
.we-bar span{display:block;font-size:13px;text-shadow:0 1px 3px rgba(0,0,0,.85)}
.we-bar i{display:block;height:8px;margin-top:3px;border-radius:4px;background:rgba(0,0,0,.5);overflow:hidden}
.we-bar b{display:block;height:100%;width:100%;transform-origin:0 50%;background:var(--c,#e8ecef);transition:transform .15s}
.we-act{position:fixed;width:64px;height:64px;border-radius:50%;border:2px solid rgba(255,255,255,.5);background:rgba(0,0,0,.35);
 color:#fff;font:600 13px system-ui;pointer-events:auto;touch-action:none;overflow:hidden;padding:0 4px}
.we-menu{position:fixed;top:max(12px,env(safe-area-inset-top));right:max(14px,env(safe-area-inset-right));width:44px;height:44px;border-radius:10px;
 border:0;background:rgba(0,0,0,.35);color:#fff;font:600 18px system-ui;pointer-events:auto;touch-action:none}
.we-shade{position:fixed;inset:0;z-index:1;display:flex;align-items:center;justify-content:center;background:rgba(4,6,10,.62);pointer-events:auto;touch-action:pan-y;
 padding:max(12px,env(safe-area-inset-top)) max(12px,env(safe-area-inset-right)) max(12px,env(safe-area-inset-bottom)) max(12px,env(safe-area-inset-left))}
.we-panel{position:relative;width:min(520px,100%);max-height:100%;overflow:auto;background:#12161c;border-radius:14px;padding:22px;box-shadow:0 18px 60px rgba(0,0,0,.5);touch-action:pan-y}
.we-panel h2{margin:0 0 12px;font-size:22px;font-weight:650;line-height:1.2}
.we-panel p{margin:0 0 14px;color:#c3ccd6;white-space:pre-wrap}
.we-panel .we-close{position:absolute;top:10px;right:10px;width:44px;height:44px;border:0;border-radius:9px;background:none;font-size:20px;line-height:1}
.we-panel .we-close:hover{background:#26303c}
.we-panel h2{padding-right:44px}
.we-panel button{font:inherit;color:inherit;cursor:pointer}
.we-buttons{display:flex;flex-direction:column;gap:8px}
.we-buttons button{min-height:46px;padding:10px 16px;border:0;border-radius:9px;background:#26303c;text-align:left}
.we-buttons button:hover{background:#30404f}
.we-panel button:disabled{opacity:.4;cursor:default}
.we-panel:focus{outline:none}
.we-panel :focus-visible{outline:2px solid #9cc4ff;outline-offset:2px}
.we-slots{display:grid;grid-template-columns:repeat(auto-fill,minmax(84px,1fr));gap:8px;margin-bottom:14px}
.we-slots button{position:relative;min-height:84px;padding:8px 6px;border:1px solid transparent;border-radius:9px;background:#1c232c;font-size:13px;overflow-wrap:anywhere}
.we-slots button:hover{background:#26303c}
.we-slots button[aria-pressed=true]{border-color:#9cc4ff}
.we-slots img{display:block;width:40px;height:40px;margin:0 auto 4px;object-fit:contain}
.we-slots em{position:absolute;right:7px;top:5px;font-style:normal;font-variant-numeric:tabular-nums;color:#c3ccd6}
.we-slide{display:flex;align-items:center;gap:12px;margin:0 0 14px}
.we-slide span{flex:0 0 38%}.we-slide input{flex:1;min-width:0;height:32px}
@media (prefers-reduced-motion:reduce){.we-bar b{transition:none}}`;

let root = null, own = null, corners = {}, live = new Map(), shade = null, panelKey = '', openPanel = null, touchKey = '', acts = [], menuOn = false, menuBtn = null;
let events = [], lastMenu = -1e9, ownExit = false, quiet = false;
const emit = (...parts) => events.push(parts.join('\n'));
const el = (tag, cls, parent) => { const e = document.createElement(tag); if (cls) e.className = cls; if (parent) parent.appendChild(e); return e; };
const setText = (e, t) => { if (e.textContent !== t) e.textContent = t; };
const askMenu = () => { const t = performance.now(); if (quiet || openPanel || t - lastMenu < 300) return; lastMenu = t; emit('menu'); };

function start() {
  if (root) return;
  el('style', '', document.head).textContent = CSS;
  own = el('style', '', document.head);
  root = el('div', '', document.body); root.id = 'we-ui'; root.lang = document.documentElement.lang || '';
  // while the mouse is captured Escape only frees it: the page sees the release, not the key
  document.addEventListener('pointerlockchange', () => { if (document.pointerLockElement) return; if (ownExit) { ownExit = false; return; } askMenu(); });
  document.addEventListener('visibilitychange', () => { if (document.hidden) askMenu(); });
  addEventListener('keydown', e => {
    if (openPanel) {
      if (!e.repeat && openPanel.close.includes(e.code)) { e.preventDefault(); e.stopPropagation(); emit('close', openPanel.id); }
    } else if (e.code === 'Escape' && !e.repeat) askMenu();
  }, true);
}

/// `state`: the whole interface as JSON (sent only when it changed).
export function ui_apply(state, silent) {
  start(); quiet = silent;
  const s = JSON.parse(state);
  setText(own, s.css);
  const seen = new Set();
  for (const it of s.items) {
    const key = it.kind + ' ' + it.id; seen.add(key);
    let l = live.get(key);
    if (!l) {
      l = { at: '' };
      if (it.kind === 'bar') { l.e = el('div', 'we-bar'); l.t = el('span', '', l.e); l.b = el('b', '', el('i', '', l.e)); l.e.setAttribute('role', 'meter'); l.e.setAttribute('aria-valuemin', '0'); l.e.setAttribute('aria-valuemax', '100'); }
      else { l.e = el('div', 'we-label' + (it.kind === 'toast' ? ' we-toast' : '')); l.t = l.e; if (it.kind === 'toast') l.e.setAttribute('role', 'status'); }
      l.e.dataset.id = it.id; live.set(key, l);
    }
    if (l.at !== it.at) { l.at = it.at; (corners[it.at] ||= el('div', 'we-corner we-' + it.at, root)).appendChild(l.e); }
    setText(l.t, it.text);
    if (l.b) { l.b.style.transform = `scaleX(${it.value})`; l.e.style.setProperty('--c', it.color || ''); l.e.setAttribute('aria-valuenow', Math.round(it.value * 100)); l.e.setAttribute('aria-label', it.text || it.id); }
  }
  for (const [key, l] of live) if (!seen.has(key)) { l.e.remove(); live.delete(key); }
  acts = s.actions; menuOn = s.menu; touchKey = '';
  panel(s.panel);
}

function panel(p) {
  const key = p ? JSON.stringify(p) : '';
  if (key === panelKey) return;
  const was = openPanel; panelKey = key; openPanel = p;
  if (!p) {
    shade.remove(); shade = null;
    const c = canvas(); if (c) { c.focus();
      // back to mouse look at once when the click that closed the panel still counts as a gesture; else the next click does it
      if (!input().touch && was.locked && c.requestPointerLock) { try { const r = c.requestPointerLock(); if (r && r.catch) r.catch(() => {}); } catch (e) {} } }
    return;
  }
  const same = was && was.id === p.id;
  p.locked = same ? was.locked : !!document.pointerLockElement;
  const dragging = same && document.activeElement && document.activeElement.type === 'range' ? document.activeElement : null;
  // a slider being dragged keeps its element: only values changed
  if (dragging && dragging.dataset.shape === shape(p)) { for (const i of shade.querySelectorAll('input')) if (i !== dragging) i.value = p.sliders.find(x => x.id === i.dataset.id).value; return; }
  if (document.pointerLockElement) { ownExit = true; document.exitPointerLock(); }
  const focus = same && document.activeElement ? document.activeElement.dataset.id : null, scroll = same ? shade.firstChild.scrollTop : 0;
  if (shade) shade.remove();
  shade = el('div', 'we-shade', root);
  for (const ev of ['pointerdown', 'pointermove', 'click']) shade.addEventListener(ev, e => e.stopPropagation());
  const box = el('div', 'we-panel', shade);
  box.setAttribute('role', 'dialog'); box.setAttribute('aria-modal', 'true'); box.setAttribute('aria-label', p.title || p.id); box.dataset.id = p.id;
  if (p.title) el('h2', '', box).textContent = p.title;
  if (p.text) el('p', '', box).textContent = p.text;
  if (p.slots.length) { const g = el('div', 'we-slots', box);
    for (const s of p.slots) { const b = el('button', '', g); b.dataset.id = s.id; b.setAttribute('aria-pressed', String(s.selected));
      if (s.icon) { const i = el('img', '', b); i.alt = ''; i.src = s.icon; }
      el('span', '', b).textContent = s.label; if (s.count !== 1) el('em', '', b).textContent = String(s.count);
      b.onclick = () => emit('click', s.id); } }
  for (const s of p.sliders) { const l = el('label', 'we-slide', box); el('span', '', l).textContent = s.label;
    const i = el('input', '', l); i.type = 'range'; i.min = 0; i.max = 1; i.step = 0.01; i.value = s.value; i.dataset.id = s.id; i.dataset.shape = shape(p);
    i.oninput = () => emit('slide', s.id, i.value); }
  if (p.buttons.length) { const g = el('div', 'we-buttons', box);
    for (const s of p.buttons) { const b = el('button', '', g); b.dataset.id = s.id; b.textContent = s.label; b.disabled = !s.on; b.onclick = () => emit('click', s.id); } }
  if (p.close.length) { const b = el('button', 'we-close', box); b.textContent = '\u2715'; b.setAttribute('aria-label', 'Close'); b.dataset.id = ' close'; b.onclick = () => emit('close', p.id); }
  // keys go to the panel now (Tab, Enter, arrows on sliders); the canvas losing focus also releases the held ones
  box.tabIndex = -1;
  const list = [...box.querySelectorAll('button:not(:disabled),input')];
  (list.find(e => e.dataset.id === focus) || (!input().touch && list[0]) || box).focus({ preventScroll: true });
  box.scrollTop = scroll;
  box.addEventListener('keydown', e => { if (e.code !== 'Tab') return; const n = [...box.querySelectorAll('button:not(:disabled),input')]; if (!n.length) return;
    const [a, z] = [n[0], n[n.length - 1]]; if (e.shiftKey && document.activeElement === a) { e.preventDefault(); z.focus(); } else if (!e.shiftKey && document.activeElement === z) { e.preventDefault(); a.focus(); } });
}
const shape = p => JSON.stringify({ ...p, locked: 0, sliders: p.sliders.map(s => s.id) });

/// Round buttons of the game's actions, in the places the built-in ones (light, jump, attack, block) leave free.
function touchButtons() {
  const i = input(), key = [i.touch, i.jumpUi, i.actionUi].join();
  if (key === touchKey) return; touchKey = key;
  for (const b of root.querySelectorAll('.we-act')) { if (b.dataset.down) emit('up', b.dataset.id); b.remove(); }
  if (menuBtn) { menuBtn.remove(); menuBtn = null; }
  if (!i.touch) return;
  const free = [...(i.jumpUi ? [] : [[96, 28]]), ...(i.actionUi ? [] : [[18, 106], [96, 106]]), [18, 184], [96, 184], [174, 28], [174, 106], [18, 262], [96, 262]];
  acts.slice(0, free.length).forEach((a, n) => {
    const b = el('button', 'we-act', root); b.dataset.id = a.id; b.textContent = a.label; b.style.right = free[n][0] + 'px'; b.style.bottom = free[n][1] + 'px';
    b.addEventListener('pointerdown', e => { e.preventDefault(); e.stopPropagation(); b.dataset.down = '1'; emit('down', a.id); });
    for (const ev of ['pointerup', 'pointercancel']) b.addEventListener(ev, () => { if (b.dataset.down) { delete b.dataset.down; emit('up', a.id); } });
  });
  if (menuOn) { menuBtn = el('button', 'we-menu', root); menuBtn.textContent = '\u2759\u2759'; menuBtn.setAttribute('aria-label', 'Menu');
    menuBtn.addEventListener('pointerdown', e => { e.preventDefault(); e.stopPropagation(); askMenu(); }); }
}

/// What happened since the last frame: `click\nid`, `slide\nid\nvalue`, `close\nid`, `down\nid`, `up\nid`, `menu`.
export function ui_events() { if (root) touchButtons(); if (!events.length) return []; const e = events; events = []; return e; }

// ---------------------------------------------------------------- sound files
// Two contexts: the game's effects stop with the game (a pausing panel suspends them together with the synthesized
// ones), music and interface sounds go on.
let snd = null;
const files = new Map(), playing = new Map(); let sndEvents = [];
function audio() {
  if (snd) return snd;
  const AC = window.AudioContext || window.webkitAudioContext; if (!AC) return null;
  const make = () => { const c = new AC(), g = c.createGain(); g.connect(c.destination); return { c, g }; };
  snd = { fx: make(), top: make(), paused: false };
  snd.music = snd.top.c.createGain(); snd.music.connect(snd.top.g);
  snd.ui = snd.top.c.createGain(); snd.ui.connect(snd.top.g);
  document.addEventListener('visibilitychange', hold);
  return snd;
}
function hold() {
  const away = document.hidden;
  for (const c of window.__weAudio || []) {
    const stop = away || (snd && snd.paused && c !== snd.top.c);
    if (stop && !c.__weHold) { c.__weHold = true; c.__weWas = c.state === 'running'; c.suspend().catch(() => {}); }
    else if (!stop && c.__weHold) { c.__weHold = false; if (c.__weWas || navigator.userActivation?.hasBeenActive) c.resume().catch(() => {}); }
  }
}
function load(url, keep) {
  let p = files.get(url);
  if (!p) {
    p = fetch(url).then(r => { if (!r.ok) throw new Error('HTTP ' + r.status); return r.arrayBuffer(); })
      // the callback form: older Safari has no promise here
      .then(b => new Promise((ok, no) => audio().fx.c.decodeAudioData(b, ok, e => no(e || new Error('not a sound this browser can decode')))));
    p.catch(e => { files.delete(url); sndEvents.push('fail\n' + url + '\n' + String(e.message || e)); });
    if (keep) files.set(url, p);
  }
  return p;
}
const glide = (param, v, c, s) => { param.cancelScheduledValues(c.currentTime); param.setTargetAtTime(v, c.currentTime, s); };
function place(n, p) { const c = n.context; if (n.positionX) { n.positionX.value = p[0]; n.positionY.value = p[1]; n.positionZ.value = p[2]; } else n.setPosition(p[0], p[1], p[2]); return c; }
function stop(id, fade) {
  const v = playing.get(id); if (!v) return; playing.delete(id); v.dead = true;
  if (!v.src) return;
  glide(v.g.gain, 0, v.c, fade / 3); v.src.onended = () => { v.g.disconnect(); if (v.pan) v.pan.disconnect(); };
  try { v.src.stop(v.c.currentTime + fade); } catch (e) {}
}
async function play(o) {
  const a = audio(); if (!a) { sndEvents.push('end\n' + o.id); return; }
  const v = { dead: false, o }; playing.set(o.id, v);
  let buf; try { buf = await load(o.url, o.bus !== 'music'); } catch (e) { if (!v.dead) { playing.delete(o.id); sndEvents.push('end\n' + o.id); } return; }
  if (v.dead) return;
  const bus = o.bus === 'fx' ? a.fx : a.top; const c = v.c = bus.c;
  // before the first tap nothing can sound: a one-shot is over, a loop waits for the tap
  if (!v.o.loop && c.state !== 'running' && !c.__weHold) { playing.delete(o.id); sndEvents.push('end\n' + o.id); return; }
  const s = v.src = c.createBufferSource(); s.buffer = buf; s.loop = v.o.loop; s.playbackRate.value = v.o.pitch;
  const g = v.g = c.createGain(); g.gain.value = o.bus === 'music' ? 0 : v.o.volume; s.connect(g);
  if (o.bus === 'music') glide(g.gain, v.o.volume, c, o.fade / 3);
  let out = g;
  if (o.reach > 0) { const p = v.pan = c.createPanner(); p.panningModel = 'equalpower'; p.distanceModel = 'linear'; p.refDistance = 1; p.maxDistance = Math.max(o.reach, 1.01); p.rolloffFactor = 1; place(p, v.o.at); g.connect(p); out = p; }
  out.connect(o.bus === 'fx' ? a.fx.g : o.bus === 'music' ? a.music : a.ui);
  s.onended = () => { if (v.dead) return; v.dead = true; playing.delete(o.id); out.disconnect(); sndEvents.push('end\n' + o.id); };
  s.start();
}
/// `{mix:[master,music,effects]?, paused?, preload:[url], play:[{id,url,bus,loop,volume,pitch,reach,at,fade}], set:[{id,volume,pitch,at?}], stop:[[id,fade]], ear:[pos3,fwd3,up3]?}`
export function sound_send(json) {
  const m = JSON.parse(json);
  const a = audio(); if (!a) { for (const o of m.play) sndEvents.push('end\n' + o.id); return; }
  if (m.mix) { const [master, music, fx] = m.mix; glide(a.fx.g.gain, master * fx, a.fx.c, .03); glide(a.ui.gain, fx, a.top.c, .03); glide(a.music.gain, music, a.top.c, .03); glide(a.top.g.gain, master, a.top.c, .03); }
  if ('paused' in m) { a.paused = m.paused; hold(); }
  for (const u of m.preload) load(u, true).catch(() => {});
  for (const [id, fade] of m.stop) stop(id, fade);
  for (const o of m.play) play(o);
  for (const s of m.set) { const v = playing.get(s.id); if (!v) continue; Object.assign(v.o, s); if (!v.src) continue;
    glide(v.g.gain, s.volume, v.c, .03); glide(v.src.playbackRate, s.pitch, v.c, .03); if (s.at && v.pan) place(v.pan, s.at); }
  if (m.ear) { const l = a.fx.c.listener, e = m.ear; if (l.positionX) { ['positionX', 'positionY', 'positionZ', 'forwardX', 'forwardY', 'forwardZ', 'upX', 'upY', 'upZ'].forEach((k, i) => { l[k].value = e[i]; }); } else { l.setPosition(e[0], e[1], e[2]); l.setOrientation(...e.slice(3)); } }
}
/// `end\nid`, `fail\nurl\nwhy`.
export function sound_events() { if (!sndEvents.length) return []; const e = sndEvents; sndEvents = []; return e; }

// ---------------------------------------------------------------- saves
// One game per folder of the site: several games on one address do not see each other's saves.
const KEY = 'we-save:' + location.pathname.replace(/[^/]*$/, '');
let asked = false;
/// Empty = written, else why not.
export function save_write(slot, text) {
  try { localStorage.setItem(KEY + slot, text); } catch (e) { return String(e.name || 'Error') + ': ' + String(e.message || e); }
  // the browser may throw away the data of sites it thinks unused; asked once, on the first save
  if (!asked && navigator.storage && navigator.storage.persist) { asked = true; navigator.storage.persist().catch(() => {}); }
  return '';
}
export function save_read(slot) { try { return localStorage.getItem(KEY + slot) ?? undefined; } catch (e) { return undefined; } }
export function save_delete(slot) { try { localStorage.removeItem(KEY + slot); } catch (e) {} }
export function save_list() { const out = []; try { for (let i = 0; i < localStorage.length; i++) { const k = localStorage.key(i); if (k.startsWith(KEY) && !k.slice(KEY.length).includes('/')) out.push(k.slice(KEY.length)); } } catch (e) {} return out.sort(); }
export function unix_ms() { return Date.now(); }
