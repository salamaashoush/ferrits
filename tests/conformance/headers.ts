// bun-diverges: bun's `Headers.forEach` walks its fields in the order they
// were set where node walks them sorted, which every other member of this
// surface agrees on. node is the contract.
// `Headers`, from the Fetch standard, and the one field it treats differently
// from every other.
//
// A name appended twice becomes one field holding both values joined by a
// comma, because that is what the field grammar says a repeated field means.
// `Set-Cookie` is not that grammar: its value may contain a comma inside a
// date, so two of them joined cannot be taken apart again. The standard keeps
// those as separate fields and gives `getSetCookie` to read them, which is the
// whole reason this object may hold one name twice.

const h = new Headers();
console.log("empty:", h.get("accept"), h.has("accept"));

h.set("accept", "text/html");
console.log("set:", h.get("accept"), h.has("accept"));

h.append("accept", "application/json");
console.log("appended:", h.get("accept"));

// `set` replaces the field, however many values it had.
h.set("accept", "text/plain");
console.log("set replaces:", h.get("accept"));

// A name is a name whatever its case, which the standard says and which the
// parser here does not fold on the way in.
h.set("Content-Type", "text/plain");
console.log("case:", h.get("content-type"), h.get("CONTENT-TYPE"), h.has("Content-Type"));

// And the field that stays several.
h.append("set-cookie", "a=1; Path=/");
h.append("set-cookie", "b=2; Expires=Tue, 01 Sep 2026 00:00:00 GMT");
const cookies = h.getSetCookie();
console.log("cookies:", cookies.length);
console.log("first:", cookies[0]);
console.log("second:", cookies[1]);
// `get` still joins them, which is what the standard says it answers whether
// the values arrived as one field or several.
console.log("get joins:", h.get("set-cookie"));

// Deleting takes every field with the name rather than the first.
h.delete("set-cookie");
console.log("deleted:", h.has("set-cookie"), h.getSetCookie().length);

// A name that was never there.
console.log("missing:", h.get("x-nothing"), h.getSetCookie().length);
h.delete("x-nothing");
console.log("delete missing is fine:", h.has("x-nothing"));

// Appending to a name that has no field yet is the same as setting one.
const g = new Headers();
g.append("x-first", "1");
console.log("append first:", g.get("x-first"));

// `forEach`, which is `entries()` with the pair the other way round: the value
// comes first and the name second, which reads backwards and is what the
// standard says. The order is the sorted one every other walk uses, and a
// `set-cookie` written twice is two rows here where `get` joins them.
const walk = new Headers({ "content-type": "text/plain", "x-a": "1" });
walk.append("set-cookie", "a=1");
walk.append("set-cookie", "b=2");
walk.forEach((value, name) => {
  console.log("forEach:", name, "=", value);
});
let rows = 0;
walk.forEach(() => {
  rows++;
});
console.log("rows:", rows);
