const CACHE_NAME = 'fastmojo-offline-v3';
const OFFLINE_URLS = ['/assets/offline.html', '/assets/lost_at_sea.js'];

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(CACHE_NAME).then((cache) => cache.addAll(OFFLINE_URLS)).catch(() => {})
  );
  self.skipWaiting();
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((k) => k !== CACHE_NAME).map((k) => caches.delete(k))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener('fetch', (event) => {
  if (event.request.mode === 'navigate') {
    event.respondWith(
      fetch(event.request)
        .then((resp) => {
          if (resp.status >= 500) {
            return caches.match('/assets/offline.html').then((cached) => cached || resp);
          }
          return resp;
        })
        .catch(() => caches.match('/assets/offline.html'))
    );
  }
});
