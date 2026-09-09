function text(v: string | File): string { return typeof v === "string" ? v : v.name; }
const form = new FormData();
for (let i = 0; i < 24; i++) form.append(String(i), "heap-" + i);
const iterator = form.entries();
const first = iterator.next().value!;
form.delete("0");
for (const [key, value] of iterator) { if (key === "23") console.log(key, text(value)); }
console.log(first[0], text(first[1]));
const saved = form.getAll("1");
form.set("1", "replacement");
console.log(text(saved[0]!));
try { form.forEach(() => { throw new Error("stop"); }); } catch { console.log("caught"); }
console.log(text(form.get("1")!));
let raw: any = "original";
class Name {
 toString(): string { raw = "changed"; return "coerced"; }
}
const entryName: any = new Name();
form.append(entryName, raw);
console.log(form.get("coerced") === "original", raw === "changed");
