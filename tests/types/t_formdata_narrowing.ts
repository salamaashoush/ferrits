function seed(x: number | Date) { console.log(typeof x); }
seed(new Date(0));
function read(x: unknown) {
  if (x instanceof FormData) {
    const entry = x.get("x");
    console.log(typeof entry);
    if (entry instanceof File) console.log(entry.name);
  }
}
const f = new FormData();
f.append("x", new File(["data"], "kept.txt"));
read(f);
