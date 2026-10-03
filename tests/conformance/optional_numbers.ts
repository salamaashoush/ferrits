// Numbers that may be absent compared with each other, and a parameter whose
// default may itself be `undefined`: absence equals absence, and the default
// is what the body holds, `undefined` included.
function pick(k: number): number | undefined {
  return k > 0 ? k : undefined;
}
function nul(k: number): number | null {
  return k > 0 ? k : null;
}
const a = pick(0), b = pick(-1), c = pick(2), d = pick(2);
console.log(a === b, a !== b, c === d, a === c, a == b);
const n = nul(0), m = nul(-1);
console.log(n === m, n == a, n === a);

interface Ctx {
  pool?: number;
}
function open(ctx: Ctx, size = ctx.pool, expected?: number) {
  if (size === ctx.pool) return "default:" + size;
  return "given:" + size + (expected ?? "");
}
console.log(open({ pool: 3 }), open({}), open({ pool: 3 }, 5, 1));
