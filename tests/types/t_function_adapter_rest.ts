const tuple = (...args: [number, string]): string => args[0] + ":" + args[1];
const positional: (n: number, text: string) => string = tuple;
console.log(positional(3, "hello"), positional === tuple);

const prefix = (first: number, ...rest: number[]): string => first + ":" + rest.join(",");
const three: (a: number, b: number, c: number) => string = prefix;
console.log(three(1, 2, 3), three === prefix);
const packed: (...values: number[]) => string = prefix;
console.log(packed(4, 5, 6), packed(...[7, 8, 9]));
const all = (...values: number[]): string => values.join(",");
const split: (first: number, ...rest: number[]) => string = all;
console.log(split(10, 11, 12), split(13));
const asTuple: (...values: [number, number]) => string = all;
console.log(asTuple(14, 15), asTuple === all);
const fromTuple: (...values: number[]) => string = (...values: [number, number]): string => values[0] + "," + values[1];
console.log(fromTuple(16, 17));

const count = (...values: (number | undefined)[]): number => values.length;
const optional: (n: number, m?: number) => number = count;
console.log(optional(18), optional(18, 19), optional(18, undefined));
