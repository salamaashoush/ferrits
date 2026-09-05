type Flags = { [K in "a" | "b"]: boolean };
const f: Flags = { a: true, b: false };
console.log(f.a, f.b);
