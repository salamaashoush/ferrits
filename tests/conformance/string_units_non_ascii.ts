// Indexing and slicing a long string that is not ASCII: every position
// through the index the runtime keeps beside one, and a cut through a
// surrogate pair keeping the lone half on its side, as node does.
const parts = ["é", "😀", "z", "中", "\u{1F600}x", "bc", "q"];
let text = "";
for (let i = 0; i < 4000; i++) text += parts[(i * 5 + (i >> 3)) % parts.length]! + (i % 13 === 0 ? "😀" : "");
let h = 0;
for (let i = 0; i < text.length; i++) h = (h * 31 + text.charCodeAt(i)) | 0;
let back = 0;
for (let i = text.length - 1; i >= 0; i -= 3) back = (back * 17 + text.charCodeAt(i)) | 0;
console.log(text.length, h, back, text.charAt(1000), text.slice(2000, 2010), text.codePointAt(4321), text[63], text[64], text[65], text[127], text[128]);
const idxs = [0, 1, 63, 64, 65, 127, 128, 129, 1000, 2047, 2048, text.length - 1, text.length - 2];
const e = "a😀b😀😀c";
for (let i = 0; i <= e.length; i++) for (let j = i; j <= e.length; j++) {
  const p = e.slice(i, j);
  console.log(i, j, p.length, Array.from({ length: p.length }, (_, k) => p.charCodeAt(k).toString(16)).join(" "), JSON.stringify(e.substring(j, i)) === JSON.stringify(p), e.substr(i, j - i) === p);
}
console.log([...e].map((_, i) => e.charAt(i).length).join(""));
const found: number[] = [];
for (let at = text.indexOf("中"); at >= 0; at = text.indexOf("中", at + 1)) found.push(at);
console.log(found.length, found.slice(0, 5).join(","), found.slice(-3).join(","), text.lastIndexOf("bc"), text.indexOf("zé", 3000), text.search(/x/), /q/.exec(text.slice(100))?.index);

// Long ASCII runs between the others, which the index steps over eight bytes
// at a time, with the others landing on and either side of its block edges.
let mostly = "";
for (let i = 0; i < 3000; i++) mostly += i % 61 === 0 ? "é" : i % 127 === 0 ? "😀" : i % 97 === 0 ? "中" : String.fromCharCode(97 + (i % 26));
let sum = 0;
for (let i = 0; i < mostly.length; i++) sum = (sum * 33 + mostly.charCodeAt(i)) | 0;
const at = [62, 63, 64, 65, 127, 128, 129, 191, 192, 193, 255, 256, 1023, 1024, 1025, mostly.length - 1];
console.log(mostly.length, sum, at.map((i) => mostly.charCodeAt(i)).join(","), mostly.indexOf("中", 1000), mostly.lastIndexOf("é"), mostly.slice(120, 140));
const units = new Uint16Array(mostly.length);
console.log(Buffer.from(units.buffer).write(mostly, "utf16le"), units[63], units[127], units[2999]);
