import assert from 'node:assert/strict';
import { test } from 'node:test';

import { passwordError } from './password.ts';

test('a new password is 8 to 64 bytes without control characters, as the root takes it', () => {
  assert.equal(passwordError('12345678'), null);
  assert.equal(passwordError('zażółćgę'), null);
  assert.equal(passwordError('x'.repeat(64)), null);
  assert.match(passwordError('short') ?? '', /At least 8/);
  assert.match(passwordError('x'.repeat(65)) ?? '', /Too long/);
  assert.match(passwordError('ż'.repeat(33)) ?? '', /Too long/, 'bytes, not characters');
  assert.match(passwordError('battery\tstaple') ?? '', /cannot be typed/);
});
