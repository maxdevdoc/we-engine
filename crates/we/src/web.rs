//! Page bridge. On wasm the probe lives in a wasm-bindgen `inline_js` module: it is imported (and its top level
//! runs) before the wasm instance starts, so the GPU hooks are in place before wgpu asks for a device. A game
//! needs no logic in index.html. Native builds get stdout/argv fallbacks with the same signatures.
//!
//! Protocol (what `we run` / `we snapshot` read): POST /report `{stage, t, run, ...}` beacons, one final
//! report with `frame_ms_p50/p95/max`, `first_frame_ms`; POST /snapshot?pose=&run= with a PNG body.

#[cfg(target_arch = "wasm32")]
mod imp {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(inline_js = r#"
const T = () => performance.now();
const Q = new URLSearchParams(location.search);
const env = { ua: navigator.userAgent, webgpu: !!navigator.gpu, dpr: devicePixelRatio, run: Q.get('run') };
let reported = false, rafN = 0, steady = null;
const post = (body) => fetch('/report', { method: 'POST', body: JSON.stringify(body) }).catch(() => {});
const stage = (name, extra) => post({ stage: name, t: T(), ua: env.ua, run: env.run, ...(extra || {}) });
let hudEl = null;
function hudSet(text) {
  if (!hudEl) { hudEl = document.getElementById('hud'); }
  if (!hudEl) { hudEl = document.createElement('div'); hudEl.id = 'hud'; document.body.appendChild(hudEl); }
  hudEl.textContent = text;
}
stage('boot', { secure: isSecureContext, gpu: !!navigator.gpu });
// Loading veil (ADR 0027): a full-screen cover with a CSS spinner from boot to scene-ready. While WebKit compiles
// pipelines no frame is presented and the main thread waits in the rendering update (frames of seconds on a cold
// shader cache); the spinner is a compositor animation and keeps turning. A shell with its own `#we-veil` element
// keeps it (the engine only removes it at scene-ready); `?veil=0` shows the scene while it assembles.
let veil = document.getElementById('we-veil');
if (!veil && Q.get('veil') !== '0' && document.body) { veil = document.createElement('div'); veil.id = 'we-veil';
  veil.innerHTML = '<style>@keyframes we-spin{to{transform:rotate(360deg)}}#we-veil{position:fixed;inset:0;z-index:5;background:#05060c;display:flex;align-items:center;justify-content:center;transition:opacity .3s}#we-veil i{width:44px;height:44px;border-radius:50%;border:3px solid rgba(255,255,255,.16);border-top-color:rgba(255,255,255,.75);animation:we-spin 1s linear infinite;will-change:transform}#hud{z-index:6}</style><i></i>';
  document.body.appendChild(veil); }
function veilOff() { const v = veil; if (!v) return; veil = null; v.style.opacity = '0'; v.style.pointerEvents = 'none'; setTimeout(() => v.remove(), 350); }
addEventListener('unhandledrejection', e => stage('unhandledrejection', { error: String(e.reason) }));
addEventListener('error', e => { const m = String(e.message || e.error); if (m.includes('Using exceptions for control flow')) return; veilOff(); hudSet('ERROR: ' + m);
  // where it was thrown (which glue function: a typed-array view over wasm or mapped GPU memory?) + memory state
  stage('page-error', { error: m.slice(0, 500), stack: String((e.error && e.error.stack) || '').slice(0, 1500), file: e.filename, line: e.lineno, col: e.colno, gpu_live_mb: memMb(), raf: rafN });
  post({ error: m, ...env }); });
if (!navigator.gpu) {
  const msg = isSecureContext
    ? 'WE-0001 WebGPU is not available in this browser (Safari 26+/Chrome 113+; iOS: Settings > Safari > Advanced > Feature Flags > WebGPU).'
    : 'WE-0001 WebGPU needs a secure context: open via http://localhost or https:// (`we run` does this).';
  hudSet(msg); post({ error: msg, code: 'WE-0001', secure: isSecureContext, ...env });
}
// frame pacing seen by the browser: first 10 consecutive rAF intervals < 50 ms = "steady"
const raf0 = requestAnimationFrame.bind(window); let rafPrev = 0, rafOk = 0;
// cpuLast: ms spent inside the previous frame's rAF callbacks = the engine's whole frame on the main thread (wasm is single-threaded)
let cpuLast = 0;
// FC: GPU work issued per frame (the engine renders inside the rAF callback): draw calls (draw/drawIndexed/
// drawIndirect/drawIndexedIndirect on render passes), render passes, compute dispatches, render/compute pipelines
// created and the ms spent creating them (WebKit compiles synchronously there). `last` = the previous frame.
// Several rAF callbacks run per frame (the engine's, the texture reaper's tick): they share the frame's timestamp, so
// counters and CPU time are summed per timestamp and published when the next frame's first callback starts.
const FC = { draws: 0, passes: 0, dispatches: 0, pipes: 0, pipeMs: 0, last: [0, 0, 0, 0, 0] };
// `h` of a shader module = FNV-1a of the WGSL the browser got (after the compat pass); `wgsl_hash` in the trace = the
// same over all modules' hashes, sorted. Equal between two loads of one build = every shader had the same text, so
// the browser's shader cache can serve it (it did not before ADR 0027: Bevy's composed shaders came out shuffled).
function fnv(str) { let h = 2166136261; for (let i = 0; i < str.length; i++) { h ^= str.charCodeAt(i); h = Math.imul(h, 16777619); } return (h >>> 0).toString(16).padStart(8, '0'); }
const PT = []; const SM = new WeakMap(); const SMN = []; const LZ = { declared: 0, built: 0, unbuilt: new Map() };
// Fresh shader modules (ADR 0027; WebKit only; `?freshmods=0` turns it off). In WebKit a GPUShaderModule that has
// already built a pipeline generates different Metal source for its next one, even for the same entry points with
// only another cull mode or depth state: Metal's shader cache misses and the whole shader is compiled again (1.1 s
// per extra `we_clusters_draw` variant on iPhone 11 with a cold cache). A new module from the same WGSL generates
// the first pipeline's source again, which is a cache hit (5 ms). So each module builds one pipeline and every
// later pipeline gets its own copy (SRC keeps the descriptors for that; FR counts the copies).
const FRESH = Q.get('freshmods') !== '0' && /AppleWebKit/.test(navigator.userAgent) && !/Chrom(e|ium)\//.test(navigator.userAgent);
const SRC = new WeakMap(); const USED = new WeakSet(); const FR = { copies: 0 };
function freshen(dev, d) { const copies = new Map(), first = []; let out = d;
  for (const st of ['vertex', 'fragment', 'compute']) { const x = d[st], src = x && SRC.get(x.module); if (!src) continue;
    if (!USED.has(x.module)) { first.push(x.module); continue; }
    let m = copies.get(x.module); if (!m) { m = GPUDevice.prototype.createShaderModule.call(dev, src); SM.set(m, SM.get(x.module)); FR.copies++; copies.set(x.module, m); }
    if (out === d) out = Object.assign({}, d); out[st] = Object.assign({}, x, { module: m }); }
  for (const m of first) USED.add(m); return out; }
// per pipeline: `gpu_ms` = time the GPU process spent on it alone (from the later of its call and the previous
// pipeline's completion to its own completion); `shaders` = the distinct WGSL modules with their sizes.
function pipeTrace() { let prev = 0; const r1 = x => Math.round(x * 10) / 10;
  const list = PT.map(e => { const from = Math.max(prev, e.t); const g = e.done ? Math.max(0, e.done - from) : null; if (e.done) prev = Math.max(prev, e.done);
    return { k: e.k, label: e.label, t: Math.round(e.t), raf: e.raf, sync_ms: r1(e.sync), gpu_ms: g === null ? null : r1(g), probe_ms: e.probe === null ? null : r1(e.probe), done_t: e.done ? Math.round(e.done) : null, sh: e.sh, ep: e.ep, wgsl: e.len, depth_only: e.depth_only, samples: e.samples }; });
  return { n: list.length, declared: LZ.declared, module_copies: FR.copies, never_built: Object.fromEntries(LZ.unbuilt), sync_ms: r1(PT.reduce((s, e) => s + e.sync, 0)), gpu_ms: r1(list.reduce((s, e) => s + (e.gpu_ms || 0), 0)),
    modules: SMN.length, wgsl_bytes: SMN.reduce((s, m) => s + m.len, 0), wgsl_hash: fnv(SMN.map(m => m.h).sort().join('')), shader_modules: SMN.slice(0, 200), list }; }
let frameTs = -1, cpuAcc = 0;
// Frame pipeline (`frame_pipeline` in the report): per frame the rAF timestamp, callback start/end, the last
// queue.submit and when that submit's GPU work completed (onSubmittedWorkDone). Tells whether the browser
// overlaps the CPU of frame n+1 with the GPU of frame n (iOS Safari: measured serial) and what gates rAF.
const FP = []; let fpCur = null;
// `?raf=task`: run the engine's frame in a task posted from the rAF callback, i.e. right after this rendering update
// has presented the previous frame. WebKit (iOS) fires rAF only once the GPU finished the last presented frame, so a
// frame computed inside rAF has its CPU and GPU strictly in series; computed in the task after it, the CPU of frame
// n+1 runs while the GPU still renders frame n (presented one rendering update later: +1 frame of latency).
const rafMode = Q.get('raf') || '';
const mc = new MessageChannel(); const mq = []; let batch = 0; mc.port1.onmessage = () => { batch++; const q = mq.splice(0); for (const f of q) f(); };
// Frame pace (decision 0040): with paceMs > 0 a rendering update comes to nothing until that many ms have passed since
// the last drawn one. Decided once per rAF timestamp, so all callbacks of a frame stay together; a callback put off
// keeps the id its owner may cancel. A timestamp that went back never holds a frame.
let paceMs = 0, paceTs = -1, paceLast = -1e9, paceGo = true, rafId = 1e6; const rafs = new Map();
const cancel0 = cancelAnimationFrame.bind(window);
window.cancelAnimationFrame = id => { if (rafs.has(id)) { cancel0(rafs.get(id)); rafs.delete(id); } else cancel0(id); };
window.requestAnimationFrame = cb => { const id = ++rafId;
  const go = ts => {
    if (ts !== paceTs) { paceTs = ts; paceGo = !(ts >= paceLast && ts - paceLast < paceMs); if (paceGo) paceLast = ts; }
    if (!paceGo) { rafs.set(id, raf0(go)); return; }
    rafs.delete(id);
    if (rafMode === 'task') { mq.push(() => frameCb(cb, ts)); mc.port2.postMessage(0); } else frameCb(cb, ts); };
  rafs.set(id, raf0(go)); return id; };
export function set_pace(ms) { paceMs = ms; }
let frameKey = -1;
function frameCb(cb, ts) {
  // one frame = the callbacks of one rendering update (task mode: of one posted batch; the rAF timestamp can repeat)
  const key = rafMode === 'task' ? batch : ts;
  if (key !== frameKey) { frameKey = key; frameTs = ts; rafN++; rafOk = (ts - rafPrev < 50) ? rafOk + 1 : 0; rafPrev = ts; if (rafOk === 10 && steady === null) steady = T();
    cpuLast = cpuAcc; cpuAcc = 0; FC.last = [FC.draws, FC.passes, FC.dispatches, FC.pipes, FC.pipeMs]; FC.draws = FC.passes = FC.dispatches = FC.pipes = FC.pipeMs = 0;
    fpCur = { ts, start: T(), end: 0, sub: 0, nsub: 0, done: 0 }; FP.push(fpCur); if (FP.length > 12000) FP.splice(0, 2000); }
  const c0 = T();
  try { cb(ts); } finally { cpuAcc += T() - c0; if (fpCur) fpCur.end = T(); } }
if (window.GPUQueue) { const qs = GPUQueue.prototype.submit;
  GPUQueue.prototype.submit = function (bufs) { const r = qs.call(this, bufs); const f = fpCur;
    if (f && Q.get('fp') !== '0') { f.sub = T(); const n = ++f.nsub; this.onSubmittedWorkDone().then(() => { if (f.nsub === n) f.done = T(); }); }
    return r; }; }
function pipeStats(n) {
  const fr = FP.slice(-(n + 1)); const pick = (g) => { const v = []; for (let i = 0; i + 1 < fr.length; i++) { const x = g(fr[i], fr[i + 1]); if (Number.isFinite(x)) v.push(x); }
    v.sort((a, b) => a - b); return v.length ? { p50: +v[v.length >> 1].toFixed(2), p95: +v[Math.floor((v.length - 1) * 0.95)].toFixed(2) } : null; };
  return { frames: fr.length - 1,
    raf_lag: pick(a => a.start - a.ts),                       // callback start after the rAF timestamp
    callback: pick(a => a.end - a.start),                     // CPU inside the frame's rAF callbacks
    submit_to_done: pick(a => a.done && a.sub ? a.done - a.sub : NaN), // GPU wall time of the frame's work after its last submit
    done_to_next_raf: pick((a, b) => a.done ? b.start - a.done : NaN),   // next callback after this frame's GPU work completed
    end_to_next_raf: pick((a, b) => b.start - a.end),         // main thread idle between frames
    // share of frames whose GPU work was still running when the next frame's callback started (CPU/GPU overlap)
    overlap_share: (() => { let k = 0, m = 0; for (let i = 0; i + 1 < fr.length; i++) if (fr[i].done) { m++; if (fr[i].done > fr[i + 1].start) k++; } return m ? +(k / m).toFixed(3) : null; })(),
    interval: pick((a, b) => b.start - a.start),
    // last 30 frames: [rAF ts, callback start, end, last submit, GPU done] relative to the first callback start (ms)
    trace: (() => { const t = fr.slice(-30); const z = t.length ? t[0].start : 0; return t.map(f => [f.ts - z, f.start - z, f.end - z, f.sub ? f.sub - z : null, f.done ? f.done - z : null].map(x => x === null ? null : Math.round(x * 10) / 10)); })() }; }
if (window.GPURenderPassEncoder) {
  for (const k of ['draw', 'drawIndexed', 'drawIndirect', 'drawIndexedIndirect']) { const o = GPURenderPassEncoder.prototype[k];
    if (o) GPURenderPassEncoder.prototype[k] = function (a, b, c, d, e) { FC.draws++; return o.call(this, a, b, c, d, e); }; }
  const brp = GPUCommandEncoder.prototype.beginRenderPass;
  GPUCommandEncoder.prototype.beginRenderPass = function (d) { FC.passes++; return brp.call(this, d); };
  for (const k of ['dispatchWorkgroups', 'dispatchWorkgroupsIndirect']) { const o = GPUComputePassEncoder.prototype[k];
    if (o) GPUComputePassEncoder.prototype[k] = function (a, b, c) { FC.dispatches++; return o.call(this, a, b, c); }; }
  // PT (`pipeline_trace` in the report, ADR 0027): every pipeline built: label, shader sizes, ms inside the call and
  // when the GPU process had finished it (onSubmittedWorkDone issued right after the call resolves once WebKit's GPU
  // process has worked through everything sent before it, i.e. the Metal compile of this pipeline; pipelines built
  // in the same frame resolve together, so `gpu_ms` is exact per frame, not per pipeline).
  // `?pipeprobe=1` (measurement only): after each build a mapped-at-creation buffer is created and its range taken,
  // which WebKit answers synchronously from the GPU process, i.e. after the compile: `probe_ms` per pipeline.
  //
  // Lazy pipelines (ADR 0027; `?lazypipes=0` turns it off): createRender/ComputePipeline returns a stand-in and the
  // real pipeline is built at its first setPipeline / getBindGroupLayout. Bevy's plugins create pipelines for
  // features a scene may never use (atmosphere LUTs, SSAO, environment-map filtering, deferred lighting, unused
  // variants) and on the web every one of them is compiled before the first frames: on iPhone 11 a cold compile
  // of the unused ones alone is seconds. A stand-in costs nothing until a pass really binds it.
  const LAZY = Q.get('lazypipes') !== '0', PROBE = Q.get('pipeprobe') === '1';
  const fence = dev => { const t0 = T(); try { const b = dev.createBuffer({ size: 4, usage: 4, mappedAtCreation: true }); b.getMappedRange(); b.unmap(); b.destroy(); } catch (x) {} return T() - t0; };
  for (const k of ['createRenderPipeline', 'createComputePipeline']) { const o = GPUDevice.prototype[k]; if (!o) continue;
    const build = (dev, d0) => { const d = FRESH ? freshen(dev, d0) : d0; const t0 = T(); try { return o.call(dev, d); } finally { const ms = T() - t0; FC.pipes++; FC.pipeMs += ms;
      if (PT.length < 400) { const sm = m => (m && m.module && SM.get(m.module)) || null; const v = sm(d.vertex), f = sm(d.fragment), c = sm(d.compute);
        const e = { k: k === 'createRenderPipeline' ? 'r' : 'c', label: String(d.label || '').slice(0, 80), t: t0, sync: ms, done: 0, raf: rafN, probe: null,
          sh: [v, f, c].filter(Boolean).map(x => x.id), len: [v, f, c].filter(Boolean).reduce((s, x) => s + x.len, 0),
          depth_only: !d.fragment && !d.compute, samples: (d.multisample && d.multisample.count) || 1,
          ep: [d.vertex, d.fragment, d.compute].filter(Boolean).map(x => String(x.entryPoint || '')) };
        if (PROBE) e.probe = fence(dev);
        PT.push(e); try { dev.queue.onSubmittedWorkDone().then(() => { e.done = T(); }); } catch (x) {} } } };
    GPUDevice.prototype[k] = function (d) { LZ.declared++;
      if (!LAZY) { LZ.built++; return build(this, d); }
      const dev = this, label = String(d.label || ''); let real = null; LZ.unbuilt.set(label, (LZ.unbuilt.get(label) || 0) + 1);
      return { label, __weReal() { if (!real) { real = build(dev, d); LZ.built++; const n = LZ.unbuilt.get(label) - 1; if (n > 0) LZ.unbuilt.set(label, n); else LZ.unbuilt.delete(label); } return real; },
        getBindGroupLayout(i) { return this.__weReal().getBindGroupLayout(i); } }; }; }
  const unlazy = p => (p && p.__weReal) ? p.__weReal() : p;
  for (const C of [window.GPURenderPassEncoder, window.GPUComputePassEncoder, window.GPURenderBundleEncoder]) { if (!C) continue;
    const sp = C.prototype.setPipeline; C.prototype.setPipeline = function (p) { return sp.call(this, unlazy(p)); }; }
}
// GPU memory (estimate): bytes of live GPUBuffers/GPUTextures. Freed on destroy() or when the JS GC collects the
// wrapper (wgpu's web backend never calls destroy; FinalizationRegistry sees the collection). `peak` = high-water mark.
const MEM = { buf: 0, tex: 0, peak: 0, bufN: 0, texN: 0 };
const memMb = () => Math.round((MEM.buf + MEM.tex) / 1048576);
if (window.GPUDevice) {
  const bppOf = f => /rgba32/.test(f) ? 16 : /rgba16|rg32|depth32float-stencil8/.test(f) ? 8 : /^(r8|stencil8)/.test(f) ? 1 : /^(rg8|r16|depth16)/.test(f) ? 2 : /astc|etc2|bc[1-7]/.test(f) ? 1 : 4;
  const sizeOf = new WeakMap();
  const fr = globalThis.FinalizationRegistry ? new FinalizationRegistry(h => { MEM[h.k] -= h.b; MEM[h.k + 'N']--; }) : null;
  const add = (o, b, k) => { MEM[k] += b; MEM[k + 'N']++; const m = MEM.buf + MEM.tex; if (m > MEM.peak) MEM.peak = m; const h = { b, k }; sizeOf.set(o, h); if (fr) fr.register(o, h, h); return o; };
  const gone = o => { const h = sizeOf.get(o); if (h && !h.d) { h.d = true; MEM[h.k] -= h.b; MEM[h.k + 'N']--; if (fr) fr.unregister(h); } };
  const D = GPUDevice.prototype, cb = D.createBuffer, ct = D.createTexture;
  D.createBuffer = function (d) { return add(cb.call(this, d), (d && d.size) || 0, 'buf'); };
  D.createTexture = function (d) { const t = ct.call(this, d); const s = d.size, w = s.width ?? s[0], h = s.height ?? s[1] ?? 1, l = s.depthOrArrayLayers ?? s[2] ?? 1;
    return add(t, w * h * l * bppOf(String(d.format)) * (d.sampleCount || 1) * ((d.mipLevelCount || 1) > 1 ? 1.34 : 1), 'tex'); };
  const bd = GPUBuffer.prototype.destroy, td = GPUTexture.prototype.destroy;
  GPUBuffer.prototype.destroy = function () { gone(this); this.__weGone = globalThis.__weDestroyer || 'engine'; return bd.call(this); };
  GPUTexture.prototype.destroy = function () { gone(this); return td.call(this); };
  // WebKit hands back a short ArrayBuffer (or throws) from getMappedRange when the buffer could not be allocated or is
  // not mapped any more; wgpu then throws `RangeError: Length out of range of buffer`. Say which buffer and why.
  const gmr = GPUBuffer.prototype.getMappedRange; let shortN = 0;
  const why = (b, want, got, err) => { if (shortN++ < 8) stage('mapped-range-short', { want, got, err, label: b.label || '', size: b.size, usage: b.usage, map_state: b.mapState, destroyed_by: b.__weGone || null, live_mb: memMb(), raf: rafN }); };
  GPUBuffer.prototype.getMappedRange = function (off, size) { let ab;
    try { ab = gmr.call(this, off, size); } catch (e) { why(this, size, -1, String(e).slice(0, 200)); throw e; }
    const want = size !== undefined ? size : this.size - (off || 0); if (ab.byteLength < want) why(this, want, ab.byteLength, null); return ab; };
}
const gpuMem = () => ({ live: memMb(), peak: Math.round(MEM.peak / 1048576), buffers: Math.round(MEM.buf / 1048576), textures: Math.round(MEM.tex / 1048576), buffer_count: MEM.bufN, texture_count: MEM.texN });
// Startup: which part of "adapter -> device" is download, wasm compile, app build or the device request itself.
const wasmTiming = () => { const w = performance.getEntriesByType('resource').find(e => /_bg\.wasm/.test(e.name));
  return w ? { fetch_start: Math.round(w.startTime), response_end: Math.round(w.responseEnd), transfer: w.transferSize, encoded: w.encodedBodySize, decoded: w.decodedBodySize } : null; };
if (window.GPU) { const ra = GPU.prototype.requestAdapter; let n = 0;
  GPU.prototype.requestAdapter = function (o) { const i = n++, t0 = T(); const p = ra.call(this, o);
    if (i > 0) p.then(() => stage('adapter-engine', { request_t: Math.round(t0), ms: Math.round(T() - t0), wasm: wasmTiming() }), () => {}); return p; }; }
// GPU error hooks (report only; the WGSL fix itself is Rust: we-compat wraps GPUDevice.prototype.createShaderModule)
let gpuErrs = 0;
const oce = console.error.bind(console);
console.error = (...a) => { if (gpuErrs++ < 12) stage('console-error', { msg: a.map(String).join(' ').slice(0, 1500) }); oce(...a); };
// engine warnings (Bevy `warn!`, e.g. GPU clustering buffer resizes): first 12, as `console-warn` stages
let warnN = 0; const ocw = console.warn.bind(console);
console.warn = (...a) => { if (warnN++ < 12) stage('console-warn', { msg: a.map(String).join(' ').slice(0, 800) }); ocw(...a); };
if (window.GPUAdapter) {
  const rd = GPUAdapter.prototype.requestDevice;
  GPUAdapter.prototype.requestDevice = async function (d) {
    const t0 = T();
    const dev = await rd.call(this, d);
    const lim = (d && d.requiredLimits) || {};
    stage('device', { requiredFeatures: d && d.requiredFeatures ? [...d.requiredFeatures] : [], request_t: Math.round(t0), request_ms: Math.round(T() - t0),
      required_limits: Object.fromEntries(Object.entries(lim).filter(([, v]) => v !== undefined)) });
    dev.addEventListener('uncapturederror', e => { if (gpuErrs++ < 12) stage('gpu-error', { error: e.error.message.slice(0, 1500) }); });
    let shN = 0;
    // `?shadersalt=N` (measurement only): a no-op statement with the number N at the top of every entry point, so no
    // shader matches what the browser's on-disk shader cache holds: a cold-cache load on demand (ADR 0027).
    const salt = Q.get('shadersalt'); let saltN = 0;
    // `?shaderdump=1` (analysis only): every module's WGSL goes to the run log as a `shader-dump` event; with the
    // `sh` / `ep` of `pipeline_trace` that is each pipeline's source (crates/we-compat/tests/pipeline_cost.rs).
    const DUMP = Q.get('shaderdump') === '1';
    const salted = desc => (!salt || !desc.code) ? desc : Object.assign({}, desc, { code: desc.code.replace(/@(?:fragment|vertex|compute)\b[^{]*?\bfn\b[^{]*\{/g, h => h + ' var we_salt_' + (saltN++) + ': f32 = ' + (+salt) + '.25; we_salt_' + (saltN - 1) + ' += 1.0; ') });
    dev.createShaderModule = desc0 => { const desc = salted(desc0); const ts = T(); const m = GPUDevice.prototype.createShaderModule.call(dev, desc); const id = shN++; if (FRESH) SRC.set(m, desc);
      const rec = { id, h: fnv(desc.code || ''), label: String(desc.label || '').slice(0, 80), len: (desc.code || '').length, t: Math.round(ts), sync_ms: Math.round((T() - ts) * 10) / 10, info_ms: null }; SM.set(m, rec); SMN.push(rec); if (DUMP) stage('shader-dump', { id, label: rec.label, code: desc.code || '' });
      m.getCompilationInfo().then(() => { rec.info_ms = Math.round(T() - ts); }, () => {});
      m.getCompilationInfo().then(ci => { const errs = ci.messages.filter(x => x.type === 'error'); if (errs.length && gpuErrs++ < 12) {
        const lines = (desc.code || '').split('\n'); const ln = errs[0].lineNum || 0;
        stage('shader-error', { id, label: desc.label || '', msgs: errs.slice(0, 3).map(x => `${x.lineNum}:${x.linePos} ${x.message}`), ctx: lines.slice(Math.max(0, ln - 4), ln + 2).join('\n').slice(0, 1200), len: (desc.code || '').length }); } }); return m; };
    dev.lost.then(i => stage('device-lost', { reason: i.reason, message: i.message }));
    return dev;
  };
}
if (navigator.gpu) navigator.gpu.requestAdapter().then(a => stage('adapter', a ? { features: [...a.features], limits: Object.fromEntries(['maxTextureDimension2D','maxStorageBuffersPerShaderStage','maxComputeWorkgroupStorageSize','maxBufferSize','maxStorageBufferBindingSize','maxColorAttachments'].map(k => [k, a.limits[k]])), info: a.info ? { vendor: a.info.vendor, architecture: a.info.architecture } : null } : { error: 'null adapter' })).catch(e => stage('adapter', { error: String(e) }));
document.addEventListener('visibilitychange', () => stage('visibility', { vis: document.visibilityState })); // hidden tabs get ~no rAF: no frames, no report
let beats = 0; const hb = setInterval(() => { const c = document.getElementById('we'); const RL = (globalThis.__weReaper || {}).log || []; stage('heartbeat', { raf: rafN, gpu_live_mb: memMb(), canvas: c ? [c.width, c.height] : null, vis: document.visibilityState, focus: document.hasFocus(), reaped_n: RL.length, reaped: RL.filter(x => x[0] === 'T').slice(-8).concat(RL.slice(-4)) }); if (++beats >= 10) clearInterval(hb); }, 5000);
// PWA: service worker from the standard shell (sw.js), never during automated runs (stale caches would lie)
if ('serviceWorker' in navigator && !env.run && isSecureContext && Q.get('sw') !== '0') navigator.serviceWorker.register('./sw.js').catch(() => {});

// Audio: browsers create AudioContexts suspended until a user gesture (iOS Safari always). Track them and resume
// on the first tap/click/key, so `Sounds` (feature audio) start without game code.
(() => { const AC = window.AudioContext || window.webkitAudioContext; if (!AC) return; const all = [];
  const W = function (...a) { const c = new AC(...a); all.push(c); return c; }; W.prototype = AC.prototype;
  window.AudioContext = W; if (window.webkitAudioContext) window.webkitAudioContext = W;
  window.__weAudio = all; // page.js holds contexts (pause, hidden tab): those are not resumed by a tap
  const resume = () => all.forEach(c => { if (c.state !== 'running' && !c.__weHold) c.resume().catch(() => {}); });
  for (const ev of ['pointerdown', 'keydown', 'touchend']) addEventListener(ev, resume, { capture: true }); })();
const inp = { mx: 0, my: 0, lx: 0, ly: 0, flash: 0, jump: 0, attack: 0, block: false, touch: false, jumpUi: false, actionUi: false, installed: false };
window.__weInput = inp; // page.js: is the touch interface on, which round buttons are taken
export function install_input() {
  if (inp.installed) return; inp.installed = true;
  const canvas = document.getElementById('we') || document.querySelector('canvas');
  const coarse = matchMedia('(pointer: coarse)').matches;
  if (canvas) canvas.addEventListener('click', () => { if (!inp.touch && canvas.requestPointerLock) { try { const p = canvas.requestPointerLock(); if (p && p.catch) p.catch(() => {}); } catch (e) {} } });
  document.addEventListener('mousemove', e => { if (document.pointerLockElement) { inp.lx += e.movementX; inp.ly += e.movementY; } });
  // touch UI: left half = virtual stick, right half = drag to look, button = flashlight
  const ui = document.createElement('div');
  ui.innerHTML = '<div id="we-stick" style="position:fixed;width:110px;height:110px;margin:-55px 0 0 -55px;border-radius:50%;border:2px solid rgba(255,255,255,.35);display:none;pointer-events:none"><div style="position:absolute;left:35px;top:35px;width:40px;height:40px;border-radius:50%;background:rgba(255,255,255,.35)"></div></div>'
    + '<button id="we-flash" style="position:fixed;right:18px;bottom:28px;width:64px;height:64px;border-radius:50%;border:2px solid rgba(255,255,255,.5);background:rgba(0,0,0,.35);color:#fff;font:600 13px system-ui;display:none;touch-action:none">F</button>'
    + '<button id="we-jump" style="position:fixed;right:96px;bottom:28px;width:64px;height:64px;border-radius:50%;border:2px solid rgba(255,255,255,.5);background:rgba(0,0,0,.35);color:#fff;font:600 20px system-ui;display:none;touch-action:none">&#8679;</button>'
    + '<button id="we-attack" style="position:fixed;right:18px;bottom:106px;width:64px;height:64px;border-radius:50%;border:2px solid rgba(255,255,255,.5);background:rgba(0,0,0,.35);color:#fff;font:600 13px system-ui;display:none;touch-action:none">ATK</button>'
    + '<button id="we-block" style="position:fixed;right:96px;bottom:106px;width:64px;height:64px;border-radius:50%;border:2px solid rgba(255,255,255,.5);background:rgba(0,0,0,.35);color:#fff;font:600 13px system-ui;display:none;touch-action:none">BLK</button>';
  document.body.appendChild(ui);
  const stick = document.getElementById('we-stick'), knob = stick.firstChild, btn = document.getElementById('we-flash');
  const jbtn = document.getElementById('we-jump');
  const abtn = document.getElementById('we-attack'), kbtn = document.getElementById('we-block');
  const showTouch = () => { inp.touch = true; btn.style.display = 'block'; if (inp.jumpUi) jbtn.style.display = 'block'; if (inp.actionUi) { abtn.style.display = 'block'; kbtn.style.display = 'block'; } };
  if (coarse) showTouch();
  btn.addEventListener('pointerdown', e => { e.preventDefault(); e.stopPropagation(); inp.flash++; });
  jbtn.addEventListener('pointerdown', e => { e.preventDefault(); e.stopPropagation(); inp.jump++; });
  abtn.addEventListener('pointerdown', e => { e.preventDefault(); e.stopPropagation(); inp.attack++; });
  kbtn.addEventListener('pointerdown', e => { e.preventDefault(); e.stopPropagation(); inp.block = true; });
  for (const ev of ['pointerup', 'pointercancel', 'pointerleave']) kbtn.addEventListener(ev, () => { inp.block = false; });
  let moveId = null, lookId = null, ox = 0, oy = 0, px = 0, py = 0;
  const R = 55;
  const down = e => { if (e.pointerType !== 'touch') return; showTouch();
    if (e.clientX < innerWidth / 2 && moveId === null) { moveId = e.pointerId; ox = e.clientX; oy = e.clientY; stick.style.left = ox + 'px'; stick.style.top = oy + 'px'; stick.style.display = 'block'; }
    else if (lookId === null) { lookId = e.pointerId; px = e.clientX; py = e.clientY; } };
  const move = e => { if (e.pointerId === moveId) { let dx = e.clientX - ox, dy = e.clientY - oy; const l = Math.hypot(dx, dy); if (l > R) { dx *= R / l; dy *= R / l; }
      inp.mx = dx / R; inp.my = -dy / R; knob.style.transform = `translate(${dx}px,${dy}px)`; }
    else if (e.pointerId === lookId) { inp.lx += (e.clientX - px) * 2.2; inp.ly += (e.clientY - py) * 2.2; px = e.clientX; py = e.clientY; } };
  const up = e => { if (e.pointerId === moveId) { moveId = null; inp.mx = 0; inp.my = 0; stick.style.display = 'none'; knob.style.transform = ''; } if (e.pointerId === lookId) lookId = null; };
  addEventListener('pointerdown', down, { passive: false }); addEventListener('pointermove', move, { passive: false });
  addEventListener('pointerup', up); addEventListener('pointercancel', up);
}
/// [move_x, move_y, look_dx, look_dy, flash_presses, touch_ui, jump_presses, attack_presses, block_held] — look and the press counters reset on read.
export function read_input() { const r = [inp.mx, inp.my, inp.lx, inp.ly, inp.flash, inp.touch ? 1 : 0, inp.jump, inp.attack, inp.block ? 1 : 0]; inp.lx = 0; inp.ly = 0; inp.flash = 0; inp.jump = 0; inp.attack = 0; return new Float32Array(r); }
/// Third-person games: the round jump button next to the flashlight one (touch devices only).
/// Combat games: round attack and block buttons above the jump / flashlight ones (touch devices only).
export function set_action_ui(on) { inp.actionUi = on; for (const id of ['we-attack', 'we-block']) { const b = document.getElementById(id); if (b) b.style.display = on && inp.touch ? 'block' : 'none'; } }
export function set_jump_ui(on) { inp.jumpUi = on; const b = document.getElementById('we-jump'); if (b) b.style.display = on && inp.touch ? 'block' : 'none'; }
export function set_flash_ui(on) { const b = document.getElementById('we-flash'); if (b) b.style.background = on ? 'rgba(255,230,160,.45)' : 'rgba(0,0,0,.35)'; }
export function now() { return T(); }
export function cpu_last() { return cpuLast; }
/// Previous frame: [draw calls, render passes, compute dispatches, pipelines created, ms creating them, GPU live MB].
export function frame_counters() { return new Float64Array([...FC.last, memMb()]); }
// Bytes received so far: compressed bodies of every finished resource fetch (wasm, JS, assets, pages), the
// numbers behind `scene.stream.bytes_*` (ADR 0025). The buffer default (250 entries) is too small for paged scenes.
try { performance.setResourceTimingBufferSize(20000); } catch (e) {}
export function net_bytes() { let b = 0, n = 0; for (const e of performance.getEntriesByType('resource')) { b += e.encodedBodySize || e.transferSize || 0; n++; } return new Float64Array([b, n]); }
export function query() { return location.search; }
export function user_agent() { return navigator.userAgent; }
// the device's screen in CSS pixels and its pixel ratio (profile detection: an iPhone's user agent names no model)
export function screen_info() { return new Float32Array([screen.width || 0, screen.height || 0, devicePixelRatio || 1]); }
export function hud(text) { hudSet(text); }
export function stage_json(name, json) { let x = {}; try { x = JSON.parse(json); } catch (e) { x = { raw: String(json) }; }
  if (name === 'main') x.wasm = wasmTiming(); // wasm downloaded + compiled + instantiated: Rust code runs
  if (name === 'wasm-start' && window.__weShell) window.__weShell.started = true; // Rust runs: the shell's stall watchdog stands down
  if (name === 'scene-ready') { x.pipeline_trace = pipeTrace(); x.raf = rafN; veilOff(); const h = document.getElementById('hud'); if (h && /^loading/.test(h.textContent)) h.textContent = ''; }
  if (name === 'assets-loaded') { const r = performance.getEntriesByType('resource').filter(e => e.name.includes('/assets/'));
    x.transfer_bytes = r.reduce((s, e) => s + (e.transferSize || 0), 0); x.files = r.length; }
  stage(name, x); }
export function fatal(code, msg) { veilOff(); hudSet(code + ' ' + msg); post({ error: code + ' ' + msg, code, ...env }); }
export function report(json) {
  if (reported) return; reported = true;
  const r = JSON.parse(json);
  const w = performance.getEntriesByType('resource').find(e => e.name.endsWith('_bg.wasm'));
  Object.assign(r, env, { steady_frame_ms: steady, wasm_bytes: w ? w.transferSize : 0, gpu_memory_mb: gpuMem(), frame_pipeline: pipeStats(r.frames || 600), pipeline_trace: pipeTrace(), raf_count: rafN });
  post(r).then(closeRunTab);
}
// Automated runs close their own tab when done (`we run` cannot reach Safari tabs on an iPhone). Browsers let a
// page close itself when its tab has a single history entry, which a launched URL has; `&keep=1` (`--keep-open`)
// keeps it. The `tab-close` beacon is what `we run` counts as `tabs_closed`.
function closeRunTab() {
  if (!env.run || Q.get('keep') === '1') return;
  stage('tab-close', { history: history.length });
  setTimeout(() => { try { window.close(); } catch (e) {} setTimeout(() => stage('tab-still-open', { history: history.length }), 1200); }, 400);
}
export function post_snapshot(pose, run, meta, bytes) {
  const u = '/snapshot?pose=' + encodeURIComponent(pose) + '&run=' + encodeURIComponent(run) + '&meta=' + encodeURIComponent(meta);
  hudSet('snapshot ' + pose + ': sending ' + bytes.length + ' B');
  fetch(u, { method: 'POST', body: bytes, headers: { 'Content-Type': 'image/png' } })
    .then(r => {
      hudSet('snapshot ' + pose + ': ' + (r.ok ? 'sent' : 'HTTP ' + r.status));
      window.__weSnapshot = r.ok ? 'ok' : 'fail';
      // &then=a,b : reload at the next pose (fresh state per pose); `we snapshot` relies on this
      const q = new URLSearchParams(location.search); const rest = (q.get('then') || '').split(',').filter(Boolean);
      if (r.ok && rest.length) { q.set('pose', rest[0]); if (rest.length > 1) q.set('then', rest.slice(1).join(',')); else q.delete('then'); location.replace('?' + q.toString()); }
      else if (r.ok) closeRunTab();
    })
    .catch(e => { hudSet('snapshot ' + pose + ': ' + e); window.__weSnapshot = 'fail'; });
}
"#)]
    extern "C" {
        pub fn install_input();
        pub fn read_input() -> Vec<f32>;
        pub fn set_flash_ui(on: bool);
        pub fn set_jump_ui(on: bool);
        pub fn set_action_ui(on: bool);
        pub fn now() -> f64;
        pub fn cpu_last() -> f64;
        pub fn set_pace(ms: f64);
        pub fn frame_counters() -> Vec<f64>;
        pub fn net_bytes() -> Vec<f64>;
        pub fn query() -> String;
        pub fn user_agent() -> String;
        pub fn screen_info() -> Vec<f32>;
        pub fn hud(text: &str);
        #[wasm_bindgen(js_name = stage_json)]
        pub fn stage(name: &str, json: &str);
        pub fn fatal(code: &str, msg: &str);
        pub fn report(json: &str);
        pub fn post_snapshot(pose: &str, run: &str, meta: &str, bytes: &[u8]);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::sync::OnceLock;
    use std::time::Instant;

    fn t0() -> Instant {
        static T0: OnceLock<Instant> = OnceLock::new();
        *T0.get_or_init(Instant::now)
    }
    pub fn install_input() {
        t0();
    }
    pub fn read_input() -> Vec<f32> {
        vec![0.0; 9]
    }
    pub fn set_flash_ui(_: bool) {}
    pub fn set_jump_ui(_: bool) {}
    pub fn set_action_ui(_: bool) {}
    /// ms since process start (the web side: since navigation start).
    pub fn now() -> f64 {
        t0().elapsed().as_secs_f64() * 1000.0
    }
    /// No rAF natively: the phases are summed instead.
    pub fn cpu_last() -> f64 {
        0.0
    }
    pub fn set_pace(_: f64) {}
    /// No WebGPU wrappers natively: zeros (draw calls etc. are counted on the web only).
    pub fn frame_counters() -> Vec<f64> {
        vec![0.0; 6]
    }
    /// Natively nothing is downloaded: [bytes, requests] = zeros.
    pub fn net_bytes() -> Vec<f64> {
        vec![0.0; 2]
    }
    /// `WE_QUERY="k=v&.."` plus `--k v` / `--flag` command-line args, as one query string.
    pub fn query() -> String {
        let mut parts: Vec<String> = std::env::var("WE_QUERY").ok().into_iter().filter(|s| !s.is_empty()).collect();
        let a: Vec<String> = std::env::args().skip(1).collect();
        let mut i = 0;
        while i < a.len() {
            if let Some(k) = a[i].strip_prefix("--") {
                match a.get(i + 1).filter(|v| !v.starts_with("--")) {
                    Some(v) => {
                        parts.push(format!("{k}={v}"));
                        i += 1;
                    }
                    None => parts.push(format!("{k}=1")),
                }
            }
            i += 1;
        }
        parts.join("&")
    }
    pub fn screen_info() -> Vec<f32> {
        Vec::new()
    }
    pub fn user_agent() -> String {
        format!("native/{}", std::env::consts::OS)
    }
    pub fn hud(text: &str) {
        if std::env::var("WE_HUD").is_ok() {
            eprintln!("HUD {}", text.replace('\n', " | "));
        }
    }
    pub fn stage(name: &str, json: &str) {
        println!("STAGE {name} {json}");
    }
    pub fn fatal(code: &str, msg: &str) {
        eprintln!("{code} {msg}");
        println!("FATAL {code} {msg}");
    }
    pub fn report(json: &str) {
        println!("REPORT {json}");
    }
    #[allow(dead_code)]
    pub fn post_snapshot(_: &str, _: &str, _: &str, _: &[u8]) {}
}

pub(crate) use imp::*;

/// `?k=v` lookup in a query string (also accepts a leading `?`, `%2C` for commas).
pub(crate) fn query_get(q: &str, key: &str) -> Option<String> {
    q.trim_start_matches('?').split('&').filter(|s| !s.is_empty()).find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, "1"));
        (k == key).then(|| percent_decode(v))
    })
}

/// `%XX` escapes (the shell's `then=` reload re-encodes `:` and `,` of `?knobs=`).
fn percent_decode(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match b[i] {
            b'%' if i + 2 < b.len() => {
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 3;
                        continue;
                    }
                    _ => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| v.to_string())
}
