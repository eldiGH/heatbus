// The certificate the page is served under (docs/notes/admin-page.md): what the root says of it, and the files of the
// owner's own put together for the root, which checks them (`heatbus_node::admin::certificate`).

import type { Trouble } from './attention.ts';
import type { Certificate } from './messages.ts';
import { span } from './time.ts';

/** A certificate that ends within this wants a look: one that renews itself is replaced long before. */
export const SOON_MS = 14 * 86_400_000;
/** The longest body the root takes (`MAX_PEM`). */
const MAX_PEM = 8 * 1024;

/**
 * The certificates and the key in `files` as one text for the root, or why there is nothing to send. What several of
 * them hold goes once; the order does not matter, as the root puts the key's certificate first.
 */
export function bundle(files: readonly string[]): { pem: string } | { error: string } {
  const blocks = files.flatMap((text) =>
    [...text.matchAll(/-----BEGIN ([A-Z0-9 ]+)-----[\s\S]*?-----END \1-----/g)].map(([whole, label = '']) => ({
      text: whole.replaceAll('\r', ''),
      label,
    })),
  );
  const kept = blocks.filter((block, i) => blocks.findIndex(({ text }) => text === block.text) === i);
  const certificates = kept.filter(({ label }) => label === 'CERTIFICATE');
  const keys = kept.filter(({ label }) => label.endsWith('PRIVATE KEY'));
  if (certificates.length === 0) {
    return {
      error: 'There is no certificate in PEM form here. Choose its file, such as fullchain.pem, and its key’s.',
    };
  }
  if (keys.length === 0) {
    return { error: 'The certificate’s private key is missing. Choose its file too, such as privkey.pem.' };
  }
  const pem = [...certificates, ...keys].map(({ text }) => `${text}\n`).join('');
  return pem.length > MAX_PEM ? { error: 'These certificates are longer than the coordinator holds.' } : { pem };
}

/** Where the page opens under `certificate`: at the first of its names that is one, not a wildcard. */
export function address({ names }: Certificate): string | null {
  const name = names.find((n) => !n.startsWith('*'));
  if (name === undefined) return null;
  return `https://${name.includes(':') ? `[${name}]` : name}/`;
}

/** The names of `certificate`, in words. */
export function namesWords({ names, more }: Certificate): string {
  const all = more > 0 ? [...names, `${more} more`] : names;
  return all.length > 0 ? all.join(', ') : 'none';
}

/** What is wrong with `certificate` at `now`, the root's time where it has one; `null` where nothing is. */
export function certificateTrouble({ own, until }: Certificate, now: number | null): Trouble | null {
  if (!own || until === null || now === null) return null;
  if (now > until) {
    return { severity: 'wait', text: 'The page’s certificate has expired: browsers warn before they open the page' };
  }
  if (until - now > SOON_MS) return null;
  return { severity: 'wait', text: `The page’s certificate expires in ${span(until - now)}` };
}

/** `fingerprint` as browsers show it: pairs of capitals with colons between. */
export function fingerprintWords(fingerprint: string): string {
  return (fingerprint.match(/../g) ?? []).join(':').toUpperCase();
}
