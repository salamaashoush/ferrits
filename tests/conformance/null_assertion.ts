// `x!` says a value is there and nothing static can prove it. node reaches the
// same point and throws a `TypeError` off the read that follows; this used to
// answer `0` for a length, and for a pointer payload it walked the null.
//
// The test is emitted at the assertion and nowhere else, so an assertion that
// holds is the read it always was.

const table: { [k: string]: string } = { a: "A" };
const list: string[] = ["x", "y"];

console.log(table["a"]!.length, table["a"]!.toUpperCase());
console.log(list[1]!.length, list[0]!);

try {
  console.log(table["missing"]!.length);
} catch (e) {
  console.log("caught", (e as Error).name);
}

export {};
