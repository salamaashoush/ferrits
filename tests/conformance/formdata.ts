// Ordered entries, live Web IDL cursors, File identity, and tagged values.
function text(v: string | File | null): string { return typeof v === "string" ? v : v === null ? "null" : "file"; }
const f = new FormData();
f.append("a", "first");
f.append("b", "second");
const it = f.entries();
console.log(it.next().value![0]);
f.append("c", "third");
for (const [k,v] of it) console.log(k, text(v));
f.append("d", "fourth");
console.log(it.next().done);
f.forEach((v,k,self) => { console.log("each",k,text(v),self === f); if(k === "a") self.append("e", "fifth"); });
console.log(Array.from(f.entries()).length);
const b = new Blob(["hello"], {type:"text/plain"});
f.append("blob", b);
const bf = f.get("blob");
if (bf instanceof File) console.log(bf.name, bf.size, bf.type, bf instanceof Blob);
const file = new File(["world"], "old.txt", {lastModified:42});
f.append("file", file);
console.log(f.get("file") === file);
f.append("renamed", file, "new.txt");
const renamed = f.get("renamed");
if (renamed instanceof File) console.log(renamed.name, renamed.lastModified, renamed === file);
const d: any = new Blob(["dynamic"]);
f.append("dynamic", d);
const result = f.get("dynamic");
console.log(result instanceof File);
console.log(f instanceof FormData);

const form = new FormData();
form.append("a", "first");
form.append("b", "middle");
form.append("a", "last");
console.log(text(form.get("a")), text(form.get("missing")), form.getAll("a").length);
for (const [name, value] of form) console.log(name, text(value));
form.set("a", "changed");
form.delete("b");
console.log(form.has("a"), form.has("b"));
for (const [name, value] of form) console.log(name, text(value));

// Narrowing must use FormData's entry union even when another sum came first.
function readForm(value: unknown) {
  if (value instanceof FormData) {
    const entry = value.get("file");
    if (entry instanceof File) console.log("narrowed", entry.name);
  }
}
readForm(f);
