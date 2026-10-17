// A module binding that is the global of its own name, as Effect's `Array.ts`
// writes `export const Array = globalThis.Array`: one value in JavaScript, so
// `new Array`, `Array.isArray` and the rest read the builtin through it.
export const Array = globalThis.Array;
export const Number = globalThis.Number;
const out = new Array<number>(3);
for (let i = 0; i < 3; i++) out[i] = i * 2;
console.log(out, Array.isArray(out), Array.from([1, 2]), Number.isInteger(4), Number("12") + 1);
