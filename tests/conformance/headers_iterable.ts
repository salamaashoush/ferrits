// `Headers` and `URLSearchParams` are iterables of pairs everywhere an
// iterable goes: a spread, `Array.from`, `Object.fromEntries` and `for...of`,
// in the order `entries()` answers. Printed, `Headers` is the list as it holds
// it, in arrival order with each name's values joined, and `URLSearchParams`
// is its pairs.
const h = new Headers({ "x-salama": "1", "content-type": "text/plain" });
h.append("set-cookie", "a=1");
h.append("set-cookie", "b=2");
console.log([...h]);
console.log([...h.keys()], [...h.values()]);
for (const [k, v] of h) console.log(k, v);
console.log(Object.fromEntries(h));
console.log(Object.fromEntries(h.entries()));
console.log(Array.from(h), Array.from(h, ([k]) => k));

const q = new URLSearchParams("a=salama&b=ashoush&a=2");
console.log([...q], Object.fromEntries(q), Array.from(q).length);

const m = new Map([["k", 1]]);
console.log(Object.fromEntries(m.entries()), Array.from(m));

class Range {
  *[Symbol.iterator]() {
    yield 1;
    yield 2;
  }
}
console.log(Array.from(new Range(), (x) => x * 10));

console.log(h);
console.log(new Headers());
console.log(q);
console.log(new URLSearchParams());
console.log({ h, q });

const cased = new Headers({ "X-Salama": "1" });
cased.append("x-salama", "2");
cased.append("Set-Cookie", "a");
cased.append("set-cookie", "b");
console.log(cased);

console.log(new Response("x", { headers: { "X-A": "1" } }).headers);
console.log(new Response("y", { headers: { a: "1", "Content-Type": "text/html", b: "2" } }).headers);
console.log([...new Response("z", { headers: { b: "1" } }).headers]);
console.log(new URL("http://example.com/p?x=1").searchParams);
