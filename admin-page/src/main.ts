// The admin page's entry: the global styles and the app.

import './app.css';

import { mount } from 'svelte';

import App from './App.svelte';
import { styled } from './lib/style.ts';

const target = document.getElementById('app');
if (!target) throw new Error('index.html has no #app');

/** Whether the global styles count: a refused stylesheet leaves an empty one, so its link does not tell. */
const there = () => getComputedStyle(document.documentElement).getPropertyValue('--font') !== '';
await styled({
  there,
  again: () =>
    new Promise((resolve) => {
      const link = document.querySelector('link[rel="stylesheet"]');
      if (!(link instanceof HTMLLinkElement)) {
        resolve(true);
        return;
      }
      const next = document.createElement('link');
      next.rel = 'stylesheet';
      next.crossOrigin = link.crossOrigin;
      next.onload = next.onerror = () => {
        resolve(there());
      };
      next.href = link.href;
      link.replaceWith(next);
    }),
  wait: () => new Promise((resolve) => setTimeout(resolve, 1000)),
});
mount(App, { target });

// The offline page's (`worker/sw.ts`). Refused under a certificate the browser does not trust: the page then does
// without. Not from the development server, which has no `/sw.js`.
if (import.meta.env.PROD && 'serviceWorker' in navigator) {
  navigator.serviceWorker.register('sw.js').catch(() => undefined);
}
