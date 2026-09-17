// Half a surrogate pair in a property's name, which is legal JavaScript and
// has no UTF-8: written in a literal, read out of a document, named by a type,
// looked up, deleted and written back. A name holds one as an escape of the
// compiler's own and the program holds it as the three bytes the runtime's
// strings do, so its length is one and `JSON.stringify` writes it as the
// escape node writes.

const o: Record<string, number> = { "\uD800": 1, "a\uDC00": 2 };
console.log(JSON.stringify(o), Object.keys(o).map((k) => k.length), o["\uD800"]);
const p = JSON.parse('{"\\ud800":5,"x\\udfff":6}') as Record<string, number>;
console.log(Object.keys(p).map((k) => k.length), JSON.stringify(p), p["\uD800"]);
const fixed = { "\uD800": 1, ok: 2 };
console.log(JSON.stringify(fixed), Object.keys(fixed).length);
interface Odd { "\uD800": number; "b\uDFFF"?: string; plain: boolean }
function later(text: string): string { return text.trim(); }
const typed = JSON.parse(later(' {"\\ud800":7,"b\\udfff":"x","plain":true} ')) as Odd;
console.log(typed["\uD800"], typed["b\uDFFF"], typed.plain, JSON.stringify(typed), "b\uDFFF" in typed, Object.keys(typed).map((k) => k.length));
const folded = JSON.parse('{"\\ud800":8,"plain":false}') as Odd;
console.log(folded["\uD800"], "b\uDFFF" in folded, JSON.stringify(folded));
const { "\uD800": half, ...others } = typed;
console.log(half, JSON.stringify(others));
const dyn: string = Math.random() < 2 ? "\uD800" : "plain";
const made: Record<string, number> = { [dyn]: 1 };
console.log(o[dyn], dyn in o, JSON.stringify(made), JSON.stringify(["\uD800", "ok"]), JSON.stringify(new Map([["\uDC00", 1]]).get("\uDC00")));
