// Building a string, which is what a log line, a query and a response body
// all are.
//
// Three shapes, because each one costs something different. `s = s + x` in a
// loop is what a rope exists for: flat strings make it O(n^2). A template
// literal is a fixed number of pieces whose count the compiler knows. And
// `join` is the same concatenation with the runtime doing the walk. The
// checksum reads the lengths back, which is what forces the rope to be real
// rather than a tree nobody ever asks about.
const WORDS = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"];
const N = 20000;
let sink = 0;

for (let w = 0; w < 200; w++) {
  let warm = "";
  for (let i = 0; i < 100; i++) warm = warm + WORDS[i % 6];
  sink += warm.length;
}
sink = 0;

const start = Date.now();
for (let r = 0; r < 40; r++) {
  let acc = "";
  for (let i = 0; i < N; i++) acc = acc + WORDS[i % 6] + ",";
  sink += acc.length;

  let tmpl = "";
  for (let i = 0; i < N; i++) tmpl = `${WORDS[i % 6]}=${i};`;
  sink += tmpl.length;

  const parts: string[] = [];
  for (let i = 0; i < N; i++) parts.push(WORDS[i % 6]);
  sink += parts.join("-").length;
}
console.log("strbuild:" + (Date.now() - start));
console.log("check:" + sink);
