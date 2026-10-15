// A method of an object literal handed over as a callback and called off
// another object: a body that never reads `this` does not ask the
// receiver for the view its own object had.
interface Spool { open(path: string, size: number): ((chunk: number) => void) | undefined; count: number }
interface TarOptions { stream?(path: string, size: number): ((chunk: number) => void) | undefined; name?: string }
let seen = 0;
function makeSpool(): Spool {
  return {
    count: 0,
    open(_path, size) {
      if (size < 2) return undefined;
      return (chunk) => { seen += chunk; };
    },
  };
}
const other: Spool = { count: 7, open: () => undefined };
function extract(options: TarOptions): number {
  let sum = 0;
  const files: [string, number][] = [["a", 1], ["b", 5]];
  for (const [p, s] of files) {
    const sink = options.stream?.(p, s);
    if (sink) { sink(s); sum += s; }
  }
  return sum;
}
const spool = makeSpool();
console.log(extract({ stream: spool.open, name: "t" }), extract({}), spool.count, other.count, seen);
export {};
