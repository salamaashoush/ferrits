// A `.json` import is read when the program is compiled, not when it runs.
// The file becomes the one constant it is: the field names and their types are
// known, so `data.port` is a load at an offset and there is no parser in the
// binary at all. That is more than node has, which parses the file at load and
// answers `any`.
//
// Only the default export, which is what node gives a JSON module; a named
// import of one is a syntax error there and an error naming the rule here.
import data from "./data.json" with { type: "json" };

console.log(data.name, data.port, data.debug);
console.log(data.tags[0], data.tags[1], data.tags.length);
console.log(data.limits.retries, data.limits.timeout);

// It is an ordinary value once it is here, so it walks and stringifies.
for (const t of data.tags) console.log(t.toUpperCase());
console.log(JSON.stringify(data.limits));
