// `Number(x)` where `x` may be `undefined` or `null`, which is a branch on
// which half the value turns out to be: node answers NaN for the first and
// zero for the second. It was refused as a type with no numeric form, so the
// one shape a `Map` read has could not be converted at all.
const missing: number | undefined = undefined;
const present: number | undefined = 7;
const nothing: string | null = null;
const digits: string | undefined = "12";
console.log(Number(missing), Number(present), Number(nothing), Number(digits));

const seen = new Map<string, number>();
seen.set("a", 3);
console.log(Number(seen.get("a")), Number(seen.get("b")));

const maybe: boolean | undefined = true;
console.log(Number(maybe));

const big: bigint | undefined = 42n;
console.log(Number(big));
export {};
