// JSON for values that keep what they hold behind their methods.
//
// A `Map`, a `Set`, a `Headers`, a `RegExp` and a promise each write `{}`,
// having no property of their own, and what a match answers writes as the
// array it is, a group that took nothing as `null`.
const m = "2024-05-06".match(/(\d+)-(\d+)(x)?/);
console.log(JSON.stringify(m), JSON.stringify({ m }));
console.log(JSON.stringify(new Map([["a", 1]])), JSON.stringify(new Set([1])), JSON.stringify(new Headers({ a: "b" })), JSON.stringify(/x/g));
console.log(JSON.stringify({ h: new Headers(), list: [new Map<string, number>()], p: Promise.resolve(1) }));
export {};
