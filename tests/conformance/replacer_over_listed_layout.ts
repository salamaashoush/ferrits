// `JSON.stringify` with a replacer over an object whose properties are in
// an order only the run knows. The replacer is handed a tree of plain
// values, and a string that goes into it is the object's own string: held
// by both, so counted for both. The `rc` group is what holds this one.

interface Note { title?: string; body?: string; tags?: string[] }

const note: Note = {};
note.body = "b" + String(process.argv.length);
note.title = "t" + String(process.argv.length);
note.tags = ["x", note.title];

console.log(JSON.stringify(note, (_key, value) => value));
console.log(JSON.stringify(note, (key, value) => (key === "body" ? undefined : value)));
console.log(JSON.stringify([note, note], (_key, value) => (typeof value === "string" ? value.toUpperCase() : value)));
console.log(note.title, note.body, note.tags);
