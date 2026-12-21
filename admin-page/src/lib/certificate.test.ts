import assert from 'node:assert/strict';
import { test } from 'node:test';

import { SOON_MS, address, bundle, certificateTrouble, fingerprintWords, namesWords } from './certificate.ts';
import { OWN_CERTIFICATE } from './testing.ts';

const pem = (label: string, body: string) => `-----BEGIN ${label}-----\n${body}\n-----END ${label}-----\n`;
const [LEAF, CA, KEY] = [pem('CERTIFICATE', 'bGVhZg=='), pem('CERTIFICATE', 'Y2E='), pem('PRIVATE KEY', 'a2V5')];

test('certbot’s files make one text, the server’s certificate first, each once', () => {
  const files = [
    { name: 'privkey.pem', text: KEY },
    { name: 'fullchain.pem', text: LEAF + CA },
    { name: 'chain.pem', text: CA.replaceAll('\n', '\r\n') },
    { name: 'cert.pem', text: `subject=CN\n${LEAF}` },
  ];
  assert.deepEqual(bundle(files), { pem: LEAF + CA + KEY });
  assert.deepEqual(bundle(files.slice(0, 2)), { pem: LEAF + CA + KEY });
  assert.deepEqual(bundle([{ name: 'all.pem', text: KEY + LEAF }]), { pem: LEAF + KEY });
});

test('files that lack a part say which', () => {
  const error = (text: string) => {
    const made = bundle([{ name: 'a', text }]);
    return 'error' in made ? made.error : null;
  };
  assert.match(error('rubbish') ?? '', /no certificate/);
  assert.match(error(KEY) ?? '', /no certificate/);
  assert.match(error(LEAF) ?? '', /key is missing/);
  assert.match(error(pem('CERTIFICATE', 'A'.repeat(9000)) + KEY) ?? '', /longer/);
  // An encrypted key goes up: the root says what is wrong with it.
  assert.equal(error(LEAF + pem('ENCRYPTED PRIVATE KEY', 'a2V5')), null);
  assert.equal(error(LEAF + pem('EC PRIVATE KEY', 'Proc-Type: 4,ENCRYPTED\nDEK-Info: AES-256-CBC,00\n\na2V5')), null);
});

test('the page’s address is the first name that is one', () => {
  const at = (...names: string[]) => address({ ...OWN_CERTIFICATE, names });
  assert.equal(at('*.example.com', 'heatbus.example.com'), 'https://heatbus.example.com/');
  assert.equal(at('2001:db8::7'), 'https://[2001:db8::7]/');
  assert.equal(at('*.example.com'), null);
  assert.equal(namesWords(OWN_CERTIFICATE), 'heatbus.example.com, 192.0.2.7');
  assert.equal(namesWords({ ...OWN_CERTIFICATE, names: ['a'], more: 2 }), 'a, 2 more');
  assert.equal(fingerprintWords('a70b'), 'A7:0B');
});

test('a certificate is told of from two weeks before its end, by the root’s clock', () => {
  const until = Date.UTC(2027, 0, 1);
  const own = { ...OWN_CERTIFICATE, until };
  assert.equal(certificateTrouble(own, until - SOON_MS - 1), null);
  assert.match(certificateTrouble(own, until - SOON_MS)?.text ?? '', /expires in 14 days/);
  assert.match(certificateTrouble(own, until + 1)?.text ?? '', /has expired/);
  assert.equal(certificateTrouble(own, null), null, 'the root’s clock is not set');
  assert.equal(certificateTrouble({ ...own, own: false }, until + 1), null);
});
