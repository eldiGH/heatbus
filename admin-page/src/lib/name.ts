// A name the root keeps, a room's or a group's: up to `NAME_BYTES` bytes of UTF-8 (`heatbus_node::name`).

/** The bytes a name holds. */
export const NAME_BYTES = 24;

/** `name` as the root holds it: trimmed, its bytes padded with 0 bytes. */
export function nameBytes(name: string): Uint8Array {
  const bytes = new Uint8Array(NAME_BYTES);
  bytes.set(new TextEncoder().encode(name.trim()).subarray(0, NAME_BYTES));
  return bytes;
}

/** What the root would not take in `name`; `null` for nothing. Whether there must be one is the caller's. */
export function nameFault(name: string): string | null {
  const trimmed = name.trim();
  if (/\p{Cc}/u.test(trimmed)) return 'A name is plain text, on one line.';
  if (new TextEncoder().encode(trimmed).length > NAME_BYTES) {
    return `Too long: at most ${NAME_BYTES} letters, and one with an accent counts as two.`;
  }
  return null;
}
