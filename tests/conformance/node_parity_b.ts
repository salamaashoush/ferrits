// Wave B: Pure-TS Node standard modules parity (`node:punycode`, `node:path.win32`,
// `node:string_decoder`, `node:test/reporters`).
import * as punycode from "node:punycode";
import * as path from "node:path";
import * as win32Direct from "node:path/win32";
import { StringDecoder } from "node:string_decoder";
import * as reporters from "node:test/reporters";

// 1. node:punycode
console.log("punycode:",
  punycode.version,
  punycode.encode("mañana"),
  punycode.decode("maana-pta"),
  punycode.toASCII("bücher.example"),
  punycode.toUnicode("xn--bcher-kva.example"),
  punycode.toASCII("user@bücher.example"),
  punycode.toUnicode("user@xn--bcher-kva.example"),
  punycode.ucs2.decode("😀").join(","),
  punycode.ucs2.encode([0x1f600]),
);

// 2. node:path.win32 + node:path/win32
const w = path.win32;
console.log("win32 sep/delim:", JSON.stringify(w.sep), JSON.stringify(w.delimiter), win32Direct.sep === "\\");
console.log("win32 join:", w.join("C:\\foo", "bar", "..\\baz"));
console.log("win32 normalize:", w.normalize("C:\\temp\\\\foo\\bar\\..\\"));
console.log("win32 resolve:", w.resolve("C:\\foo\\bar", "baz", "..\\qux"));
console.log("win32 isAbsolute:", w.isAbsolute("C:\\a"), w.isAbsolute("//server/share"), w.isAbsolute("a/b"));
console.log("win32 dir/base/ext:", w.dirname("C:\\a\\b\\c.txt"), w.basename("C:\\a\\b\\c.txt", ".txt"), w.extname("C:\\a\\b\\c.txt"));
console.log("win32 parse:", JSON.stringify(w.parse("C:\\path\\dir\\file.txt")));
console.log("win32 format:", w.format({ dir: "C:\\path\\dir", base: "file.txt" }));
console.log("win32 relative:", w.relative("C:\\orandea\\test\\aaa", "C:\\orandea\\impl\\bbb"));
console.log("win32 ns:", w.toNamespacedPath("C:\\foo\\bar"), w.toNamespacedPath("\\\\server\\share\\foo"));
console.log("win32 glob:", w.matchesGlob("C:\\foo\\bar.js", "C:\\foo\\*.js"), w.matchesGlob("C:\\foo\\bar.ts", "C:\\foo\\*.js"));

// 3. node:string_decoder
const sd = new StringDecoder("utf8");
const euro = Buffer.from([0xE2, 0x82, 0xAC]);
const part1 = sd.write(euro.subarray(0, 1));
console.log("sd partial:", JSON.stringify(part1), sd.lastTotal, sd.lastNeed, sd.lastChar[0], sd.lastChar.length);
const part2 = sd.write(euro.subarray(1));
console.log("sd complete:", part2, sd.lastTotal, sd.lastNeed);
console.log("sd text:", sd.text(Buffer.from("xxhello"), 2));

// 4. node:test/reporters
async function runReporters() {
  async function* events() {
    yield { type: "test:pass", data: { name: "a", testNumber: 1, nesting: 0 } };
    yield { type: "test:fail", data: { name: "b", testNumber: 2, nesting: 0 } };
  }
  let dots = "";
  for await (const chunk of reporters.dot(events())) dots += chunk;
  console.log("dot reporter:", JSON.stringify(dots.trim()));
  let hasTap = false;
  for await (const chunk of reporters.tap(events())) {
    if (chunk.includes("TAP version 13")) hasTap = true;
  }
  console.log("tap reporter:", hasTap);
}
await runReporters();
