// `Object.create(null)` as the dictionary a program makes so that a key may be
// `__proto__`: a record here, at the type the place wants or the type of the
// records copied into it, printed with the prefix node gives one.
type Linked = Record<string, number>;
const made: Linked = Object.create(null);
made["__proto__"] = 1;
made.a = 2;
console.log(made, Object.keys(made).join(","), made["__proto__"]);
let lists: Record<string, string[]> = { x: ["1"] };
const known = lists;
if (lists === known) lists = Object.assign(Object.create(null), lists);
lists.y = ["2"];
console.log(lists, known);
