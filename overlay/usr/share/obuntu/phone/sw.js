/* Offline shell only: the app's own files are cached; the API is never cached or answered from here. */
const NAME = 'obuntu-phone-v1';
const SHELL = ['/', '/app.js', '/crypto.js', '/client.js', '/style.css', '/manifest.webmanifest', '/icon.svg'];
self.addEventListener('install', (e) => { e.waitUntil(caches.open(NAME).then((c) => c.addAll(SHELL)).then(() => self.skipWaiting())); });
self.addEventListener('activate', (e) => { e.waitUntil(caches.keys().then((ks) => Promise.all(ks.filter((k) => k !== NAME).map((k) => caches.delete(k)))).then(() => self.clients.claim())); });
self.addEventListener('fetch', (e) => {
  const u = new URL(e.request.url);
  if (e.request.method !== 'GET' || u.origin !== location.origin || u.pathname.startsWith('/api/')) return;
  const key = u.pathname === '/pair' ? '/' : e.request;
  e.respondWith(fetch(e.request).then((r) => { if (r.ok) { const c = r.clone(); caches.open(NAME).then((ca) => ca.put(key, c)); } return r; })
    .catch(() => caches.match(key).then((m) => m || new Response('Offline', { status: 503 }))));
});
