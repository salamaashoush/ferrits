// A record spread into one whose values are held differently: a string is
// not the word an `unknown` holding a string is, so each value is converted
// on the way in rather than copied as the bits it was.

function environment(base: Record<string, string>): Record<string, unknown> {
  return { ...base, extra: 1 };
}
console.log(environment({ HOME: "/h", SHELL: "sh" }));

const counts: Record<string, number> = { a: 1, b: 2 };
const mixed: Record<string, number | string> = { ...counts, c: "three" };
console.log(mixed, Object.keys(mixed));

const flags: Record<string, boolean> = { on: true, off: false };
const anything: Record<string, unknown> = { first: [1], ...flags, ...counts };
console.log(JSON.stringify(anything), anything["on"] === true, anything["a"] === 1);
