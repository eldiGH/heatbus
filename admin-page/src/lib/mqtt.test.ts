import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import {
  caCommand,
  certificate,
  mqttErrors,
  mqttForm,
  mqttSettings,
  mqttStanding,
  mqttTrouble,
  mqttWhy,
  takenMqtt,
} from './mqtt.ts';
import { BROKER } from './testing.ts';

const FORM = mqttForm(BROKER);

test('the form shows no password, and a change sends only what it has', () => {
  assert.deepEqual(FORM, {
    host: 'broker.local',
    port: '',
    tls: false,
    check: true,
    commands: true,
    user: 'heatbus',
    password: null,
    prefix: 'heatbus',
  });
  assert.deepEqual(mqttSettings({ tls: true, port: '9883' }), { type: 'mqtt_settings', tls: true, port: 9883 });
  assert.deepEqual(mqttSettings({ commands: false }), { type: 'mqtt_settings', commands: false });
  assert.deepEqual(mqttSettings({ port: '', host: '', user: 'ł' }), {
    type: 'mqtt_settings',
    port: null,
    host: '',
    user: 'xYI=',
  });
  assert.deepEqual(mqttSettings({ password: '' }), { type: 'mqtt_settings', password: '' }, 'none from now on');
  assert.deepEqual(mqttSettings({ password: null }), { type: 'mqtt_settings' }, 'as it is');
  assert.deepEqual(mqttSettings({ prefix: 'heatbus' }), { type: 'mqtt_settings', prefix: '' }, 'the default');
});

test('what the root would not keep is not sent as a change', () => {
  const typed = { ...FORM, host: ' broker.local ', port: ' 01883 ', prefix: ' ' };
  assert.deepEqual(takenMqtt(typed), { ...FORM, port: '1883' });
  assert.equal(takenMqtt({ ...FORM, password: ' a ' }).password, ' a ', 'a password’s spaces count');
});

test('only what the root takes is sent', () => {
  const none = { host: null, port: null, user: null, password: null, prefix: null };
  assert.deepEqual(mqttErrors(FORM), none);
  assert.deepEqual(mqttErrors({ ...FORM, host: '', port: '65534', user: '', password: '', prefix: 'a/b' }), none);
  for (const host of ['two words', 'mqtt://broker', 'broker:1883', 'h'.repeat(65)])
    assert.ok(mqttErrors({ ...FORM, host }).host, host);
  for (const port of ['0', '65535', '-1', '1e3', '18.83']) assert.ok(mqttErrors({ ...FORM, port }).port, port);
  for (const prefix of ['a b', 'a/#', '+', '/a', 'a/', 'ł', 'p'.repeat(33)])
    assert.ok(mqttErrors({ ...FORM, prefix }).prefix, prefix);
  assert.ok(mqttErrors({ ...FORM, user: 'ł'.repeat(33) }).user);
  assert.ok(mqttErrors({ ...FORM, password: 'x'.repeat(65) }).password);
});

test('a failure is said while the next try is made', () => {
  assert.equal(mqttStanding(BROKER).words, 'Connected');
  assert.equal(mqttStanding({ ...BROKER, state: 'connecting' }).words, 'Connecting…');
  const again = { ...BROKER, state: 'connecting', failed: 'refused' };
  assert.deepEqual(mqttStanding(again), { dot: 'wait', words: 'Not connected' });
  assert.match(mqttWhy(again) ?? '', /user or the password/);
  assert.ok(mqttTrouble(again));
  assert.equal(mqttWhy(BROKER), null);
  assert.equal(mqttTrouble({ ...BROKER, state: 'waiting' }), null);
  const tls = { ...BROKER, tls: true, state: 'tls_failed', failed: 'tls_failed' };
  assert.match(mqttWhy(tls) ?? '', /Let’s Encrypt/);
  assert.doesNotMatch(mqttWhy({ ...tls, check: false }) ?? '', /Let’s Encrypt/, 'nothing is checked');
});

/** A test certificate of the root's TLS client. */
function file(name: string): Uint8Array {
  return new Uint8Array(readFileSync(new URL(`../../../crates/tls/tests/data/${name}`, import.meta.url)));
}

/** `der` as PEM. */
function pem(der: Uint8Array): string {
  const lines = btoa(String.fromCharCode(...der)).match(/.{1,64}/g) ?? [];
  return `-----BEGIN CERTIFICATE-----\r\n${lines.join('\r\n')}\r\n-----END CERTIFICATE-----\r\n`;
}

test('a root certificate is read from PEM or DER, and only one the root can use', () => {
  const root = file('root.der');
  const bytes = (text: string) => new TextEncoder().encode(text);
  assert.deepEqual(certificate(root), { der: root });
  assert.deepEqual(certificate(bytes(`subject=Home CA\n${pem(root)}`)), { der: root });
  assert.equal(caCommand(root).ca, btoa(String.fromCharCode(...root)));
  assert.equal(caCommand(null).ca, '');
  const why = (data: Uint8Array) => {
    const read = certificate(data);
    return 'error' in read ? read.error : 'taken';
  };
  assert.match(why(bytes(pem(root) + pem(root))), /several/);
  assert.match(why(bytes('-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----')), /no certificate/);
  assert.match(why(bytes('-----BEGIN CERTIFICATE-----\nA\n-----END CERTIFICATE-----')), /no certificate/);
  assert.match(why(root.slice(0, -1)), /no certificate/, 'cut short');
  assert.match(why(new Uint8Array()), /no certificate/);
  assert.notEqual(why(file('rsa-root.der')), 'taken');
});
