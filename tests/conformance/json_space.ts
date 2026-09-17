const v = { a: 1, b: [1, 2, { c: [] as number[], d: {} }], e: "x" };
console.log(JSON.stringify(v, null, 2));
console.log(JSON.stringify(v, null, 20).split("\n")[1]!.length);
console.log(JSON.stringify(v, null, "--"));
console.log(JSON.stringify(v, null, "abcdefghijklmnop").split("\n")[1]);
console.log(JSON.stringify(v, null, 0), JSON.stringify(v, null, ""), JSON.stringify([], null, 2), JSON.stringify({}, null, 2));
console.log(JSON.stringify(v, undefined, "\t"));
