// crates/wolf-web/sw.js
//
// The offline shell of the browser client: index.html, the wasm module that
// pkg/ holds, the manifest and the icons are kept in the `easywolf-shell:v1`
// cache and answered from it first, then refreshed from the network in the
// background, so the page opens at once with no connection.
//
// Game data is none of this worker's business. A streamed archive is read by
// byte ranges and stored by the engine's PersistentCache (`easywolf:*`
// caches), and a game folder or a SoundFont is fetched by the page; those
// requests pass through untouched, and so do the Range requests and the
// `?stream=` subresources the streaming reader issues. Only the shell paths
// below, and the page's own navigations, are answered here.
"use strict";

const CACHE = "easywolf-shell:v1";
const SHELL_PREFIX = "easywolf-shell:";

const SHELL_PATHS = [
  "./",
  "./index.html",
  "./manifest.webmanifest",
  "./pkg/wolf_web.js",
  "./pkg/wolf_web_bg.wasm",
  "./icon-192.png",
  "./icon-512.png",
];

const scoped = (path) => new URL(path, self.registration.scope).href;
const SHELL_URLS = new Set(SHELL_PATHS.map(scoped));
const INDEX_URL = scoped("./index.html");

self.addEventListener("install", (event) => {
  event.waitUntil(
    (async () => {
      const cache = await caches.open(CACHE);
      // One by one: a file missing from a partial deployment (a build without
      // icons, say) must not stop the rest from being kept.
      await Promise.all(
        [...SHELL_URLS].map((url) =>
          cache.add(new Request(url, { cache: "reload" })).catch((error) => {
            console.warn("[EASYWolf PWA] not cached:", url, error);
          }),
        ),
      );
      await self.skipWaiting();
    })(),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      // Only the shell's own older caches go; the `easywolf:*` caches hold
      // the player's streamed games.
      for (const name of await caches.keys()) {
        if (name.startsWith(SHELL_PREFIX) && name !== CACHE) await caches.delete(name);
      }
      await self.clients.claim();
    })(),
  );
});

/** The cached shell key a request is answered from, or null to leave it alone. */
function shellKey(request) {
  if (request.method !== "GET") return null;
  // Range requests belong to the streaming reader and its cache.
  if (request.headers.has("range")) return null;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return null;
  if (request.mode === "navigate") {
    // The page at any query (`?stream=game.zip`, `?game=...`) is the same
    // document, so a streamed game opens offline too.
    return INDEX_URL;
  }
  if (url.searchParams.has("stream")) return null;
  const bare = url.origin + url.pathname;
  return SHELL_URLS.has(bare) ? bare : null;
}

/** Fetches `request` and stores a good answer under `key`. */
async function refresh(key, request) {
  const response = await fetch(request);
  if (response.ok && response.type === "basic") {
    const cache = await caches.open(CACHE);
    await cache.put(key, response.clone());
  }
  return response;
}

async function respond(event, key) {
  const cached = await (await caches.open(CACHE)).match(key);
  if (cached) {
    // Cache first; the refresh lands for the next load.
    event.waitUntil(refresh(key, event.request).catch(() => {}));
    return cached;
  }
  try {
    return await refresh(key, event.request);
  } catch (error) {
    if (event.request.mode === "navigate") {
      const index = await (await caches.open(CACHE)).match(INDEX_URL);
      if (index) return index;
    }
    throw error;
  }
}

self.addEventListener("fetch", (event) => {
  const key = shellKey(event.request);
  if (key !== null) event.respondWith(respond(event, key));
});
