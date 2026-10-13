// irreconcilable: an argument read as a type it is not is a wrong load.
// A function asserted to a signature it does not have is checked: one read
// out of an `unknown` is asked which signature went in, and one asserted
// where both are known stops at the argument no conversion carries across.
// node calls it with whatever was passed, and `"a" + 1` is `"a1"`.
const add = (x: number): number => x + 1;

const boxed: unknown = add;
const same = boxed as (x: number) => number;
console.log(same(2));
try {
  const other = boxed as (s: string) => string;
  console.log(other("a"));
} catch (e) {
  console.log("threw", e instanceof TypeError);
}

const direct = add as unknown as (s: string) => string;
try {
  console.log(direct("a"));
} catch (e) {
  console.log("threw", e instanceof TypeError);
}
