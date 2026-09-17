const text = '{"a":1,"b":{"c":2,"d":[3,4,{"e":5}]},"f":"s"}';
const order: string[] = [];
const out = JSON.parse(text, function (key, value) { order.push(key); return typeof value === "number" ? value * 2 : value; });
console.log(JSON.stringify(out), order);
const dropped = JSON.parse(text, (key, value) => (key === "c" || key === "0" ? undefined : value));
console.log(JSON.stringify(dropped));
console.log(JSON.parse("5", (k, v) => (typeof v === "number" ? v + 1 : v)), JSON.parse('"x"', (k, v) => v + "!"));
const counted = { n: 0 };
const typed = JSON.parse('{"list":[1,2,3],"name":"n"}', (k, v) => { counted.n++; return Array.isArray(v) ? v.length : v; }) as { list: number; name: string };
console.log(typed.list, typed.name, counted.n);
function revive(key: string, value: unknown): unknown { return key === "secret" ? undefined : value; }
console.log(JSON.stringify(JSON.parse('{"secret":1,"keep":{"secret":2,"x":[{"secret":3,"y":1}]}}', revive)));
try { JSON.parse("[1,", (k, v) => v); } catch (e) { console.log((e as Error).name, (e as Error).message); }
