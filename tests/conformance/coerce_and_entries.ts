// Unary `+` and `-` over a value that is not already a number, and
// `Object.fromEntries` over a `Map`.
//
// Both are programs `tsc` accepts and this refused. `+process.argv[2]` is how
// a program reads a number out of an argument, and `Object.fromEntries(map)`
// is how one turns a table into a document; neither had a path here.

console.log(+"3", -"3", +"1.5", +"", +"  7 ", +"abc");
console.log(+"0x10", +"1e3", +true, +false, -true);
const digits = "42";
console.log(+digits + 1, -digits);

// A `Dict` and a `Map<string, V>` are one runtime object, so this is the
// table's own shape copied with a reference taken on every key and value
// rather than a walk that reinserts each.
const counts = new Map<string, number>([["a", 1], ["b", 2]]);
const doc = Object.fromEntries(counts);
console.log(JSON.stringify(doc), Object.keys(doc).join(","), doc["a"]);

// The copy is the table as it stood, so a later write to either is its own.
counts.set("c", 3);
console.log(JSON.stringify(doc), counts.size);

// Shallow, which is node's: the value is the same array on both sides.
const lists = new Map<string, string[]>([["k", ["x"]]]);
const shallow = Object.fromEntries(lists);
shallow["k"]!.push("y");
console.log(JSON.stringify(shallow), JSON.stringify(lists.get("k")));

// An empty table, and one with a hole in its entries from a delete.
console.log(JSON.stringify(Object.fromEntries(new Map<string, number>())));
const holed = new Map<string, number>([["p", 1], ["q", 2]]);
holed.delete("p");
console.log(JSON.stringify(Object.fromEntries(holed)));

// And the array form, which is what it always was.
const pairs: [string, number][] = [["m", 1], ["n", 2]];
console.log(JSON.stringify(Object.fromEntries(pairs)));
