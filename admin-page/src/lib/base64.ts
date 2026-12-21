// Base64, as texts and bytes go up to the root: its JSON reader is flat and knows no escapes.

/** `data` in base64, a text as its UTF-8. */
export function base64(data: string | Uint8Array): string {
  const bytes = typeof data === 'string' ? new TextEncoder().encode(data) : data;
  return btoa(String.fromCharCode(...bytes));
}
