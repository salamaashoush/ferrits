// Numbers through `unknown` and a union keep their value, their identity
// under `===`, `Object.is` and a map key, and their sign, whatever size and
// shape they are: integers, the edges of what a word can carry, fractions,
// `-0`, `NaN` and the infinities.
const samples: number[] = [
  0, -0, 1, -1, 7, 255, -255, 65536, 2 ** 31, -(2 ** 31), 2 ** 52 - 1, -(2 ** 52) + 1,
  2 ** 52, -(2 ** 52), 2 ** 53, 2 ** 60, 1.5, -0.25, 1e-300, 1e300, NaN, Infinity, -Infinity,
  Number.MAX_SAFE_INTEGER, Number.MIN_SAFE_INTEGER, Number.EPSILON,
];
const boxed: unknown[] = samples.map((n) => n as unknown);
const lines: string[] = [];
for (let i = 0; i < samples.length; i++) {
  const u = boxed[i];
  const back = u as number;
  lines.push(`${String(back)} ${Object.is(back, samples[i]!)} ${u === samples[i]} ${typeof u} ${1 / back}`);
}
console.log(lines.join("\n"));
const keyed = new Map<unknown, number>();
boxed.forEach((u, i) => keyed.set(u, i));
console.log(keyed.size, keyed.get(7), keyed.get(-0), keyed.get(0), keyed.get(NaN), keyed.get(2 ** 52), keyed.get(1.5));
const either: (string | number)[] = [3, "3", 4.5, -0, 2 ** 55];
console.log(either.map((v) => typeof v === "number" ? v * 2 : v + "!").join(","));
const json = JSON.parse('{"a":1,"b":-2.5,"c":[0,-0,9007199254740993,4503599627370496]}') as Record<string, unknown>;
console.log(JSON.stringify(json), Object.is((json.c as unknown[])[1], -0));
let sum = 0;
const list: any[] = [];
for (let i = -5; i < 5; i++) list.push(i);
for (const x of list) sum += x as number;
console.log(sum, list.includes(-3), list.indexOf(4), list.slice(2, 5).join(","));
