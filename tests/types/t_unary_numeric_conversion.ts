const empty: number[] = [];
const one = [2];
const many = [1, 2];
console.log(+empty, -empty, +one, -one, +many, -many);
console.log(Object.is(-empty, -0));
console.log(Number(empty), Number(one), Number(many));
const absent: (number | null | undefined)[] = [null];
console.log(+absent, -absent, Number(absent));
absent[0] = undefined;
console.log(+absent, Number(absent));
console.log(+new Uint8Array([7]), -new Float64Array([2.5]));
let calls = 0;
function source(): number[] { calls++; return [calls]; }
console.log(+source(), -source(), calls);
function negate(value: number): boolean { return Object.is(-value, -0); }
console.log(negate(0), negate(1));
const strings: (string | null | undefined)[] = ['a', null, 'b', undefined];
console.log(strings.join('|'), String(strings), `${strings}`);
const bools: (boolean | undefined)[] = [true, undefined, false];
console.log(bools.join('|'));
const numbers: (number | undefined)[] = [1, undefined, NaN, -0];
console.log(numbers.join('|'));
console.log(~'2', ~'no', ~null!, ~undefined!, ~one);
export {};
