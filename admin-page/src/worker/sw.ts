// The service worker (docs/notes/admin-page.md, "The page as an app on the phone"), built to `/sw.js`. It is there for
// the offline page alone (`lib/offline.ts`) and keeps nothing of the app, so it can never serve an old one: only
// navigations pass through it, each from the network; the script, the stylesheet and the feed load as without it.

import icon from '../icon.svg?raw';
import { navigated } from '../lib/offline.ts';

declare const self: ServiceWorkerGlobalScope;

// A new one takes over at once: it holds no state that the old one's pages could miss.
self.addEventListener('install', () => {
  void self.skipWaiting();
});
self.addEventListener('activate', (event) => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener('fetch', (event) => {
  const { request } = event;
  if (request.mode !== 'navigate' || request.method !== 'GET') return;
  event.respondWith(
    navigated(
      {
        load: (signal) => fetch(request, { signal }),
        after: (ms, f) => {
          const timer = setTimeout(f, ms);
          return () => {
            clearTimeout(timer);
          };
        },
      },
      icon,
    ),
  );
});
