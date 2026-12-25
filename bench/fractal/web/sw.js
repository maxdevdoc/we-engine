// `we` PWA service worker: offline after the first visit. Network-first for the app shell and wasm (a new
// `we build web` is picked up on the next load), cache-first for assets/. Bump VERSION to drop old caches.
// Not registered during `we run` (URLs with ?run=) so measurements never come from a stale cache.
const VERSION = 'we-1';
self.addEventListener('install', e => self.skipWaiting());
self.addEventListener('activate', e => e.waitUntil(caches.keys().then(ks => Promise.all(ks.filter(k => k !== VERSION).map(k => caches.delete(k)))).then(() => self.clients.claim())));
self.addEventListener('fetch', e => {
  const u = new URL(e.request.url);
  if (e.request.method !== 'GET' || u.origin !== location.origin || u.searchParams.has('run')) return;
  const assets = u.pathname.includes('/assets/');
  e.respondWith(caches.open(VERSION).then(async c => {
    if (assets) { const hit = await c.match(e.request); if (hit) return hit; }
    try { const r = await fetch(e.request); if (r.ok) c.put(e.request, r.clone()); return r; }
    catch (err) { const hit = await c.match(e.request, { ignoreSearch: true }); if (hit) return hit; throw err; }
  }));
});
