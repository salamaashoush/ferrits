// FormData owns entry strings, Files, and the state retained by live cursors.
// Live allocator bytes must stay constant as TURNS grows.
const TURNS = Number(process.argv[2] ?? "500");
let sink = 0;
for (let i = 0; i < TURNS; i++) {
  const form = new FormData();
  const key = "name-" + i;
  form.append(key, "old-" + i);
  form.append(key, "duplicate-" + i);
  form.append("file", new Blob(["payload-" + i]), "entry.txt");
  const values = form.getAll(key);
  const iterator = form.entries();
  const first = iterator.next().value!;
  form.set(key, "replacement-" + i);
  form.delete(key);
  sink += values.length + first[0].length;
  const entry = form.get("file");
  if (entry instanceof File) sink += entry.size;
  form.forEach((value) => { if (typeof value !== "string") sink += value.size; });
}
console.log(sink);
