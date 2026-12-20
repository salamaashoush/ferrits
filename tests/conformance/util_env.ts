// bun-diverges: bun refuses a key with a space or a `#` in it and node keeps
// both, and it drops `EXPORT` in upper case where node treats it as part of
// the name. Node is the reference the contract names.
//
// `util.parseEnv`, which is node's own `.env` reader and not `dotenv`'s.
//
// Every rule below differs from at least one other implementation, so each is
// a case here rather than a sentence somewhere: a `#` inside an unquoted value
// ends it wherever it appears, a quote lets a value carry newlines and a `#`,
// a quote with no partner is an ordinary character, `\n` is an escape inside
// double quotes and nowhere else, `export` is dropped only in lower case and
// only with whitespace after it, and a name assigned twice keeps the later
// value.
import { parseEnv } from "node:util";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const cases: string[] = [
  // The shape a file has.
  "A=1\nB=two\n# comment\nC=\"q u\"\n",
  "",
  "\n\n A=1 \n\n",
  "A=1\r\nB=2\r\n",

  // The key: trimmed, `export` dropped, an empty one skipped, and a line with
  // no `=` skipped whole.
  "A = 1 \n",
  "export A=1",
  "export   A=1",
  "exportA=1\n",
  "EXPORT A=1",
  "A\nB=2\n",
  "=1",
  "A.B=1",
  "A B=1",
  "KEY_WITH_#=1\n",
  "# A=1\n",
  "#only a comment",

  // The value: trimmed, ended by a `#` wherever one appears, and empty where
  // there is nothing after the `=`.
  "A=1 # trailing",
  "A=1#nospace",
  "A=",
  "A=#\n",
  "A = # comment only",
  "A=1  \t \n",
  "A=1 B=2",
  "A==1\n",
  "A=1=2\n",

  // Quotes, and what they change: newlines and a `#` become ordinary, the rest
  // of the line after the closing one is dropped, and an unmatched quote is
  // not a quote at all.
  "A='x y'\n",
  "A=`tick`",
  "A=`a\nb`\n",
  "A=\"line1\nline2\"",
  "A=\"a\" trailing\n",
  "A='a'b\n",
  "A=\"a\"\"b\"\n",
  "A= '' \n",
  "A=``\n",
  "A=\"unterminated",
  "A=\"unterm # x\nB=2\n",
  "A=\"x\nA2=2\n",

  // The one escape, and the ones that are not.
  "A=\\n",
  "A=\"a\\nb\"",
  "A=\"a\\tb\"",
  "A=\"a\\\"b\"",

  // The later assignment wins.
  "A=1\nA=2\n",
];

for (const c of cases) {
  console.log(JSON.stringify(c), "=>", JSON.stringify(parseEnv(c)));
}

// `process.loadEnvFile` is the same parser over a file, with each name put
// into `process.env` that is not already there. A name the environment carries
// wins, which is what makes a `.env` a default rather than an override.
const base = mkdtempSync(join(tmpdir(), "ferrits-env-"));
const file = join(base, "one.env");
process.env["FERRITS_ALREADY"] = "set by the program";
writeFileSync(
  file,
  "FERRITS_FROM_FILE=yes\nFERRITS_NUM=7\n# a comment\nFERRITS_ALREADY=from the file\n",
);
console.log("before:", process.env["FERRITS_FROM_FILE"]);
process.loadEnvFile(file);
console.log("after:", process.env["FERRITS_FROM_FILE"], process.env["FERRITS_NUM"]);
console.log("already set wins:", process.env["FERRITS_ALREADY"]);
try {
  process.loadEnvFile(join(base, "no-such.env"));
} catch (e) {
  // The path is replaced, the temporary directory being different every run.
  console.log("missing:", (e as Error).message.replaceAll(base, "<dir>"));
}
rmSync(base, { recursive: true, force: true });
