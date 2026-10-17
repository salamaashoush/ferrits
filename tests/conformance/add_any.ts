// `+` over values whose type does not say which addition it is: what each
// side holds when it runs decides, as it does in JavaScript.
function add(a: any, b: any): any {
  return a + b;
}
console.log(add(1, 2), add("Salama", 1), add(1, "x"), add(2.5, true));
console.log(add(undefined, 1), add(null, 1), add(true, true), add("", null));
console.log(add(10n, 5n), add([1, 2], "!"), add({ a: 1 }, ""), add("a", undefined));
for (const [a, b] of [[1n, 1], [Symbol("s"), 1], [Symbol("s"), "x"]] as any[][]) {
  try {
    console.log(add(a, b));
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
  }
}
const mixed: (string | number)[] = ["a", 1, "b", 2];
let joined: any = 0;
for (const m of mixed) joined = joined + m;
console.log(joined);
let total = 1;
total += add(2, 3);
total += add(true, null);
console.log(total);
