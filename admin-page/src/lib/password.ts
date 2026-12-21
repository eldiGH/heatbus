// A new password for the page, checked as the root will (`heatbus_node::admin::password::valid`): it counts bytes, not
// characters, and takes no control characters.

/** A password's bytes at least, and at most. */
const MIN_BYTES = 8;
const MAX_BYTES = 64;

/** Why the root would not take `password` as the page's; `null` where it would. */
export function passwordError(password: string): string | null {
  const bytes = new TextEncoder().encode(password).length;
  if (bytes < MIN_BYTES) return `At least ${MIN_BYTES} characters.`;
  if (bytes > MAX_BYTES) return `Too long: at most ${MAX_BYTES} characters, fewer with accented ones.`;
  if (/\p{Cc}/u.test(password)) return 'It holds a character that cannot be typed, such as a tab.';
  return null;
}
