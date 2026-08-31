// bun-diverges: bun is a different runtime and says so. It takes its own
// branch below, which is the correct answer for bun and the point of the test:
// the branch a program lands on is the runtime it is actually on.
//
// `process.versions.node` is a compatibility claim: it says the node API
// surface is present, not whose binary is running. bun and deno both answer it
// beside their own key and this compiler answers the same version they do.
// Answering `undefined`, which it used to, sent every cross-runtime library
// past its bun, deno and node branches into the browser one, which is the
// surface supported least here.
//
// The exact digits are not compared, because node's own are its real version
// and every other runtime's are a claim. What every engine agrees on is that
// the key is a string shaped like a version, which is all a program reads it
// for.
const v = process.versions;
const node = v.node;
console.log("node key is a string:", typeof node === "string");
if (node !== undefined) {
  const parts = node.split(".");
  console.log("three parts:", parts.length === 3);
  const major = parts[0] ?? "";
  console.log("major is a number:", Number.isInteger(Number(major)));
  console.log("major at least 20:", Number(major) >= 20);
}

// The runtime detection every cross-runtime library writes, in order. This is
// the line that matters: an engine has to land on its own branch.
declare const Bun: unknown;
declare const Deno: unknown;
if (typeof Bun !== "undefined") console.log("bun");
else if (typeof Deno !== "undefined") console.log("deno");
else if (node !== undefined) console.log("node");
else console.log("browser");
