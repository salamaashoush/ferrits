// bun-diverges: bun is a different runtime and says so. It takes its own
// branch below, which is the correct answer for bun and the point of the test:
// the branch a program lands on is the runtime it is actually on.
//
// `process.versions.node` is a compatibility claim: it says the node API
// surface is present, not whose binary is running. bun and deno both answer it
// beside their own key, and this compiler answers the node `mise.toml` pins.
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
  const parts = node.split("-")[0]!.split(".");
  console.log("three parts:", parts.length === 3);
  const major = parts[0] ?? "";
  console.log("major is a number:", Number.isInteger(Number(major)));
  console.log("major at least 20:", Number(major) >= 20);
  // The version an `engines` range is tested against is the same claim.
  console.log("version is the node key:", process.version === `v${node}`);
}

// One key per library that is actually linked, which is what a program reads
// to decide whether a codec or a cipher is there. The digits are each
// library's own and differ per engine, so what is compared is that the key is
// a string: node ships zlib, OpenSSL and nghttp2, and this ships zlib-ng,
// BoringSSL and the same nghttp2.
console.log("openssl:", typeof v.openssl === "string");
console.log("zlib:", typeof v.zlib === "string");
console.log("nghttp2:", typeof v.nghttp2 === "string");

// Which libraries are linked is each engine's own business and not something
// to compare: node ships brotli, zstd, v8, uv and icu and this ships none of
// them, so `v.brotli` is a string there and absent here.
//
// What every engine agrees on is only that a key holds a string. It is not
// that the string says anything: node answers `nghttp3` and `ngtcp2` as the
// empty string, having a key for each QUIC library whether or not the build
// has one. This runtime does the opposite and reports a key only for a library
// it links, because a key that appears before the code does sends the feature
// detection that reads it the wrong way. That is a difference in what is
// reported rather than in how, so what is checked here is the how.
let allStrings = true;
for (const k of Object.keys(v)) {
  if (typeof v[k] !== "string") allStrings = false;
}
console.log("every key is a string:", allStrings, Object.keys(v).length > 0);

// The runtime detection every cross-runtime library writes, in order. This is
// the line that matters: an engine has to land on its own branch.
declare const Bun: unknown;
declare const Deno: unknown;
if (typeof Bun !== "undefined") console.log("bun");
else if (typeof Deno !== "undefined") console.log("deno");
else if (node !== undefined) console.log("node");
else console.log("browser");
