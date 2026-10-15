// An array of a sum carried into an `unknown`: `Object.assign` of a layout
// holding one onto an object with an accessor, the property read back at
// its type afterwards.
type VersionIndex = (string | number)[];
interface Kept { bytes: Uint8Array; read?(start: number, end: number): Uint8Array | undefined; size?: number; etag?: string; at: number; maxAge?: number; index?: VersionIndex }
interface Head { at: number; key: string; etag?: string; maxAge?: number; index?: VersionIndex }
function inParts(size: number): Pick<Kept, "bytes" | "size" | "read"> {
  let whole: Uint8Array | undefined;
  const read = (start: number, end: number): Uint8Array | undefined => new Uint8Array(Math.min(end, size) - start);
  return {
    get bytes() {
      whole ??= read(0, size) ?? new Uint8Array(0);
      return whole;
    },
    size,
    read,
  };
}
function parseHead(text: string): (Head & { end: number }) | undefined {
  const head: Head = JSON.parse(text);
  if (typeof head.at !== "number") return undefined;
  return { ...head, end: text.length };
}
function get(text: string, parts: boolean): Kept | undefined {
  const head = parseHead(text);
  if (!head) return undefined;
  const { at, etag, maxAge } = head;
  const index = Array.isArray(head.index) ? head.index : undefined;
  if (!parts) return { bytes: new Uint8Array(2), etag, at, maxAge, index };
  return Object.assign(inParts(5), { etag, at, maxAge, index });
}
const t = '{"at":17,"key":"k","etag":"W/1","maxAge":300,"index":["1.0.2",303,789]}';
for (const parts of [false, true]) {
  const k = get(t, parts)!;
  console.log(k.bytes.length, k.size, k.etag, k.at, k.maxAge, k.index, typeof k.read);
}
export {};
