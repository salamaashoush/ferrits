// `util.parseEnv`, at two sizes.
//
//   ./target/release/tsllvm build --stats examples/leaks/util_env.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. Each call builds
// a map holding a counted string per key and per value, and the path that
// overwrites a name is the one worth measuring: the value that loses has to go
// back rather than be written over.
import { parseEnv } from "node:util";

const TURNS = Number(process.argv[2] ?? "200");

const text = [
  "A=1",
  "B=two",
  "# a comment",
  'C="quoted value"',
  "export D=4",
  "E='single'",
  "F=`a\nb`",
  "A=overwritten",
  "G=1 # trailing",
  'H="a\\nb"',
  '"unmatched',
].join("\n");

let seen = 0;
for (let i = 0; i < TURNS; i++) {
  const env = parseEnv(text);
  seen += Object.keys(env).length;
  seen += (env["A"] ?? "").length;
  seen += (env["F"] ?? "").length;
  // The empty one too, which builds a map and nothing in it.
  seen += Object.keys(parseEnv("")).length;
}
console.log("seen:", seen > 0);
