interface Kept {
  bytes: Uint8Array;
  read?(start: number, end: number): Uint8Array | undefined;
  size?: number;
  etag?: string;
  at: number;
  maxAge?: number;
}
function inParts(data: Uint8Array): Pick<Kept, "bytes" | "size" | "read"> {
  let whole: Uint8Array | undefined;
  const read = (start: number, end: number): Uint8Array | undefined => data.subarray(start, end);
  return {
    get bytes() {
      whole ??= read(0, data.length) ?? new Uint8Array(0);
      return whole;
    },
    size: data.length,
    read,
  };
}
function get(data: Uint8Array, etag: string | undefined, at: number, maxAge?: number): Kept {
  return Object.assign(inParts(data), { etag, at, maxAge });
}
const kept = get(new Uint8Array([1, 2, 3, 4]), "W/1", 1000, 60);
console.log(kept.size, kept.etag, kept.at, kept.maxAge, kept.bytes.length, kept.read?.(1, 3));
const bare = get(new Uint8Array([9]), undefined, 5);
console.log(bare.etag, bare.at, bare.maxAge, bare.bytes[0]);
// The object itself has the properties, in the order the source gave them.
const raw = inParts(new Uint8Array([7]));
Object.assign(raw, { etag: undefined as string | undefined, at: 1 });
console.log(Object.keys(raw), "etag" in raw);
