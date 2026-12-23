/* Obuntu Cross-Origin Isolation Service Worker
 * Enables SharedArrayBuffer (multi-core SMP + zero-copy SHM in unkernel)
 * on static hosts like GitHub Pages that cannot send custom COOP/COEP headers.
 * Leaves same-origin Range fetches (obuntu-desktop.erofs) untouched so chunks
 * stream directly from CDN with zero Service Worker overhead.
 */
if (typeof window === "undefined") {
  self.addEventListener("install", () => self.skipWaiting());
  self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));

  self.addEventListener("fetch", (event) => {
    const req = event.request;
    if (req.cache === "only-if-cached" && req.mode !== "same-origin") return;

    const url = new URL(req.url);
    if (url.origin !== self.location.origin) return;

    const isDocOrWorker =
      req.mode === "navigate" ||
      req.destination === "document" ||
      req.destination === "iframe" ||
      req.destination === "worker" ||
      req.destination === "sharedworker";
    if (!isDocOrWorker) return;

    event.respondWith(
      fetch(req)
        .then((res) => {
          if (res.status === 0) return res;
          const headers = new Headers(res.headers);
          headers.set("Cross-Origin-Opener-Policy", "same-origin");
          headers.set("Cross-Origin-Embedder-Policy", "credentialless");
          headers.set("Cross-Origin-Resource-Policy", "same-origin");
          return new Response(res.body, {
            status: res.status,
            statusText: res.statusText,
            headers,
          });
        })
        .catch((err) => {
          console.error("obuntu coi-serviceworker fetch error:", err);
          throw err;
        })
    );
  });
} else {
  (() => {
    if (window.crossOriginIsolated) return;
    if (!window.isSecureContext || !("serviceWorker" in navigator)) return;

    const script = document.currentScript;
    const swUrl = script && script.src ? script.src : new URL("coi-serviceworker.js", location.href).href;
    const flag = "obuntu-coi-reloaded";

    const reloadOnce = () => {
      try {
        if (sessionStorage.getItem(flag)) return;
        sessionStorage.setItem(flag, "1");
      } catch {}
      location.reload();
    };

    navigator.serviceWorker
      .register(swUrl)
      .then((reg) => {
        if (reg.active && !navigator.serviceWorker.controller) {
          reloadOnce();
          return;
        }
        reg.addEventListener("updatefound", () => {
          const nw = reg.installing;
          if (!nw) return;
          nw.addEventListener("statechange", () => {
            if (nw.state === "activated" && !window.crossOriginIsolated) {
              reloadOnce();
            }
          });
        });
      })
      .catch(() => {
        // Blocked in strict private mode; unkernel falls back to single-threaded mode cleanly.
      });
  })();
}
