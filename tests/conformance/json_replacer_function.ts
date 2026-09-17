const v = { a: 1, b: "two", c: [1, 2, 3], d: { e: 5, f: "six" } };
console.log(JSON.stringify(v, (key, value) => (typeof value === "number" ? value * 10 : value)));
console.log(JSON.stringify(v, (key, value) => (key === "b" || key === "e" ? undefined : value)));
const keys: string[] = [];
JSON.stringify(v, function (key, value) { keys.push(key); return value; });
console.log(keys);
console.log(JSON.stringify(v, (key, value) => (key === "" ? value : typeof value === "object" ? "obj" : value)));
console.log(JSON.stringify([1, 2], (k, val) => (k === "0" ? undefined : val)));
