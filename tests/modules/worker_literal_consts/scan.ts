// A scanner over bytes in a module both threads evaluate. Its constants are
// literals, so each comparison is against the byte value itself rather than
// a load of the thread's own copy of the binding.
const QUOTE = 0x22;
const BACKSLASH = 0x5c;

export function stringEnd(bytes: Uint8Array, i: number): number {
  for (i++; i < bytes.length; i++) {
    const c = bytes[i];
    if (c === QUOTE) return i + 1;
    if (c === BACKSLASH) i++;
  }
  return -1;
}

export function strings(bytes: Uint8Array): number {
  let n = 0;
  for (let i = 0; i < bytes.length; i++) {
    if (bytes[i] !== QUOTE) continue;
    const end = stringEnd(bytes, i);
    if (end < 0) break;
    n++;
    i = end - 1;
  }
  return n;
}
