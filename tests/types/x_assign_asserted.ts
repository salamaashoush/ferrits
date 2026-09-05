// A `!` on an assignment target, which is what a program writes under
// `noUncheckedIndexedAccess` and is the flag every example here is held to.
//
// The assertion is a fact about the type and nothing at run time, so what is
// assigned is the target inside it. All four shapes were refused as
// "unsupported assignment target", which made the flag this suite runs with
// something a program could not write against.
const xs: number[] = [1, 2, 3];
xs[0]! += 5;
xs[1]! = 9;
xs[2]!++;
console.log(xs.join(","));

const counts: Record<string, number> = { a: 1 };
counts["a"]! += 2;
console.log(counts["a"]);

const cells: bigint[] = [1n, 2n];
cells[0]! += 5n;
console.log(cells[0], cells[1]);

class Point {
  x = 1;
}
const p: Point | undefined = new Point();
p!.x += 41;
console.log(p!.x);

// The assertion takes the `undefined` half off the *target* as well as off a
// read, so this is a `number` being written rather than a type the operator
// is not defined for.
let n: number | undefined = 1;
n! += 4;
console.log(n);

const bytes = new Uint8Array(3);
bytes[0]! += 7;
bytes[1]!++;
console.log(bytes[0], bytes[1]);
export {};
