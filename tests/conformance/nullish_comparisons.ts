// Anything compares with `null` and `undefined`, as `tsc` allows: a `number`
// tested against `undefined` answers `false` rather than being refused.
interface Opts { sampleRate: number; length: number }
function make(o: Opts): string {
  if (o.length === undefined) return "no length";
  if (o.sampleRate == null) return "no rate";
  return `len ${o.length}`;
}
console.log(make({ sampleRate: 1, length: 2 }));
const n = 5;
console.log(n === undefined, n !== null, null == n, "s" === undefined);
export {};
