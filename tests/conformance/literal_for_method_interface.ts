// An object literal for an interface of method signatures takes each
// parameter from the interface, written as a method or as an arrow.

interface Hasher { update(chunk: Uint8Array): void; digest(): Promise<string> }
function h1(): Hasher {
  const parts: number[] = [];
  return { update: (chunk) => void parts.push(chunk.length), digest: async () => String(parts) };
}
function h2(): { update(chunk: Uint8Array): void; n(): number } {
  let k = 0;
  return { update(chunk) { k += chunk.length; }, n() { return k; } };
}
interface Tracer { trace(event: string, fields?: Record<string, unknown>): void }
const tracer: Tracer = { trace(event, fields) { console.log(event, fields); } };
const a = h1(); a.update(new Uint8Array(3)); a.digest().then(console.log);
const b = h2(); b.update(new Uint8Array(2)); console.log(b.n());
tracer.trace("x");
