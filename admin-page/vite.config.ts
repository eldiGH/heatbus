// The admin page's build (docs/notes/admin-page.md).
//
// `npm run build` writes the bundle to `dist/`, or to `HEATBUS_ADMIN_PAGE_OUT`
// where the coordinator's build.rs names it, and a gzip of each file beside it
// (`name.gz`) where that is smaller: the firmware embeds the gzip where there
// is one and serves it as it is, with `Content-Encoding: gzip`, so the board
// never compresses (`heatbus_node::admin::page`).
//
// `npm run dev` serves the page with hot reload and passes the server's routes
// on to a root on the bench: `HEATBUS_ROOT=https://<its address> npm run dev`,
// then open http://localhost:5173. Or to the simulated house, with no board:
// `cargo run -p heatbus-node-sim -- --root 127.0.0.1:8099` at the repository's
// root, then `HEATBUS_ROOT=http://127.0.0.1:8099 npm run dev` (password
// `simulated`). The root checks `Origin` against the host it was sent to, so
// the proxy sends the root's own origin.

import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { constants, gzipSync } from 'node:zlib';

import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig, type Plugin, type ProxyOptions } from 'vite';

const outDir = process.env.HEATBUS_ADMIN_PAGE_OUT ?? 'dist';
const root = process.env.HEATBUS_ROOT;

/** Every file under `dir`, recursively. */
function files(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? files(path) : [path];
  });
}

/**
 * A gzip of each file of the bundle, at the highest level, beside it where
 * that saves at least a twentieth: not the font, which WOFF2 compresses itself.
 */
function gzip(): Plugin {
  return {
    name: 'heatbus-gzip',
    apply: 'build',
    closeBundle() {
      for (const path of files(outDir).filter((p) => !p.endsWith('.gz'))) {
        const bytes = readFileSync(path);
        const packed = gzipSync(bytes, { level: constants.Z_BEST_COMPRESSION });
        if (packed.length * 20 <= bytes.length * 19) writeFileSync(`${path}.gz`, packed);
      }
    },
  };
}

/** The licence of the library `name`, as a comment for the bundle's head. */
function licence(name: string): string {
  return `/*! ${name}\n${readFileSync(join('node_modules', name, 'LICENSE'), 'utf8').trim()} */`;
}

/**
 * A route of the root's, passed on to `target`, as from the root's own page: its origin
 * is `https://` and the host, as the root checks it, also where the target is the
 * simulated house over plain HTTP (`heatbus-node-sim --root`).
 */
function toRoot(target: string, ws = false): ProxyOptions {
  const origin = `https://${new URL(target).host}`;
  return {
    target,
    ws,
    changeOrigin: true,
    // The bench's root has a self-signed certificate of its own.
    secure: false,
    configure(proxy) {
      proxy.on('proxyReq', (request) => request.setHeader('origin', origin));
      proxy.on('proxyReqWs', (request) => request.setHeader('origin', origin));
    },
  };
}

export default defineConfig({
  plugins: [svelte(), gzip()],
  build: {
    outDir,
    emptyOutDir: true,
    target: 'es2022',
    // The page's CSP is `default-src 'self'`: no `data:` URLs.
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    reportCompressedSize: false,
    // The one library in the bundle beside Svelte keeps its notice, as its licence asks: the build drops comments.
    rolldownOptions: {
      // The service worker beside the page, at the root's path, which is what it may answer for, and under a name that
      // stays: a browser asks for the same one again to see whether it changed. It shares no module with the page.
      input: { index: 'index.html', sw: 'src/worker/sw.ts' },
      output: {
        entryFileNames: ({ name }) => (name === 'sw' ? 'sw.js' : 'assets/[name]-[hash].js'),
        postBanner: ({ name }) => (name === 'sw' ? '' : licence('smol-toml')),
      },
    },
  },
  server: root
    ? {
        proxy: {
          '/login': toRoot(root),
          '/logout': toRoot(root),
          '/logout-everywhere': toRoot(root),
          '/password': toRoot(root),
          '/session': toRoot(root),
          '/release': toRoot(root),
          '/certificate': toRoot(root),
          '/place': toRoot(root),
          '/feed': toRoot(root, true),
        },
      }
    : {},
});
