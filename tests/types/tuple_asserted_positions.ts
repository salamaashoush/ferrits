// A tuple asserted to one of its length with a position narrowed, which is
// read position by position.
const rows: [string, string | string[]][] = [["a", "x"], ["b", ["y", "z"]]];
const flat = rows.map((v) => (Array.isArray(v[1]) ? [v[0], v[1].join("")] : (v as [string, string])));
console.log(JSON.stringify(flat));
const [first] = rows;
const pair = first as [string, string];
console.log(pair[1].toUpperCase());
