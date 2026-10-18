// `write` under `utf16le` into a buffer, whole code units only, a surrogate
// pair as two, which is how a scanner fills its own code-unit array.
const text = "abc é 😀 中\u{10437}x" + "z".repeat(5);
const chars = new Uint16Array(text.length);
const wrote = Buffer.from(chars.buffer).write(text, "utf16le");
console.log(wrote, Array.from(chars, (c) => c.toString(16)).join(" "), text.length);
const small = Buffer.alloc(7);
console.log(small.write(text, "utf16le"), [...small].join(","), small.write("ab", 1, "utf16le"), [...small].join(","), small.write("abcd", 0, 3, "utf16le"));
