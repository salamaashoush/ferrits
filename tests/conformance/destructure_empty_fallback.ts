// `const { a } = x ?? {}` reads each name off `x` where it is there and
// answers `undefined` where it is not, which is what tsc's normalisation of
// the empty literal types it as.

interface State { inputs: string[]; hash: string; size: number; exec?: boolean }
function show(state: State | undefined, parts: State[]): string {
  const { inputs, hash } = state ?? {};
  const { size, exec = false } = parts[0] ?? {};
  const { hash: h2 } = state || {};
  return JSON.stringify([inputs, hash, size, exec, h2]);
}
console.log(show(undefined, []));
console.log(show({ inputs: ["a"], hash: "h", size: 3 }, [{ inputs: [], hash: "x", size: 7, exec: true }]));
