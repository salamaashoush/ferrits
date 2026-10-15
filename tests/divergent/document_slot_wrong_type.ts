// irreconcilable: a slot read as a type it does not hold is a wrong load.
// A record read out of a document keeps a property whose value its type does
// not hold, and the property stops where it is read, or where every value is
// handed over at the type at once. node hands the document's value on.
const text = '{"w":{"name":"fl","deps":{"a":"1"}}}';
const doc = JSON.parse(text) as { w: Record<string, Record<string, string>> };
try {
  console.log(doc.w["name"]);
} catch (e) {
  console.log("threw", e instanceof TypeError);
}
try {
  console.log(Object.values(doc.w).length);
} catch (e) {
  console.log("threw", e instanceof TypeError);
}
console.log(Object.keys(doc.w), doc.w["deps"]!["a"]);
