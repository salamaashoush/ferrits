function src(s: string): string { return s.trim(); }
interface Cfg { name: string; n: number[] }
function load(text: string): Cfg { return JSON.parse(text); }
function takes(c: Cfg): number { return c.n.length; }
function parse<T>(text: string): T { return JSON.parse(text) as T; }
const doc = src('{"name":"x","n":[1,2,3]}');
console.log(load(doc).name, takes(JSON.parse(doc)), parse<Cfg>(doc).n[2], parse<number[]>(src("[4,5]"))[1], (JSON.parse(doc) as Cfg).name);
const clone = JSON.parse(JSON.stringify({ a: [1, 2], b: { c: "d" } })) as { a: number[]; b: { c: string } };
console.log(clone.a[1], clone.b.c);
let later: Cfg;
later = JSON.parse(doc);
console.log(later.n.length);
