// An array of typed arrays under an `unknown`. The runtime made the elements
// and gave the array the one table it has for an array's slots, which reads
// them as arrays; the array is told the typed array's own where it is
// widened, so each element is written, tested and read back as what it is.
function show(label: string, value: unknown): void {
  console.log(label, Array.isArray(value), typeof value, JSON.stringify(value));
}

const chunks: Uint8Array[] = [new Uint8Array([1, 2]), new Uint8Array([3])];
show("chunks", chunks);
const held: unknown = chunks;
const back = held as Uint8Array[];
console.log(back.length, back[0] === chunks[0], back[1]![0]);

// Through a function whose type parameter is the caller's: what it answers
// travels as an `unknown` and comes back the array it was.
interface Limiter {
  <T>(task: (n: number) => Promise<T>): Promise<T>;
  readonly limit: number;
}
function make(): Limiter {
  let limit = 2;
  const run = async <T>(task: (n: number) => Promise<T>): Promise<T> => {
    const value = await task(limit);
    limit++;
    return value;
  };
  return Object.defineProperty(run, "limit", { get: () => limit }) as Limiter;
}
const net = make();
const bytes = await net(async (n) => [new Uint8Array(n), new Uint8Array(n + 1)]);
console.log(bytes.length, bytes[1]!.length, bytes[0] instanceof Uint8Array, net.limit);
const text = await net(async (n) => "x".repeat(n));
console.log(text, net.limit);
const floats: Float64Array[] = [new Float64Array([1.5])];
show("floats", floats);

export {};
