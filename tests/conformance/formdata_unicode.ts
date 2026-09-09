// FormData applies the shared well-formed string conversion.
const high = "😀".split("")[0]!;
console.log(high.isWellFormed(), high.toWellFormed() === "�");
const f = new FormData();
f.append(high, high);
console.log(f.has("�"), f.get("�") === "�");
const file = new File(["x"], "x");
f.append("file", file, high);
const entry = f.get("file");
if (entry instanceof File) console.log(entry.name === "�");
