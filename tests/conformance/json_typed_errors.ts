function src(s: string): string { return s + ""; }
const bad = ["{", "[1,2", '{"a":1,}', "[1,]", "{'a':1}", '{"a" 1}', "[1] x", "", "  ", "nul", "tru", "+1", "01", "1.", ".5", "1e", '"abc', '"\\x"', '"\\u12"', '"a\nb"', "﻿[]", "[1 2]", '{"a":1 "b":2}', "undefined", "NaN", "Infinity", "[,]", "{,}", '{"a"}', "/*c*/1", "1//c", "[ 1]", '{"a":1}}', "]", "}"];
for (const b of bad) {
  try { JSON.parse(src(b)); console.log("ok?", JSON.stringify(b)); } catch (e) { console.log((e as Error).name, "|", (e as Error).message); }
}
for (const b of bad) {
  try { const v = JSON.parse(src(b)) as number[]; console.log("ok?", v.length); } catch (e) { console.log("typed", (e as Error).name, "|", (e as Error).message); }
}
