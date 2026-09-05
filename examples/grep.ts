// grep, over a pattern that is not known until the program runs.
//
// This is the example `new RegExp` exists for. Every other pattern in this
// repository is written down where it is used and compiled into its own
// function; this one arrives as `argv[2]`, so there is nothing to compile and
// the runtime matcher in `runtime/regexp.c` is what runs it.
//
// engines-only is not set: node runs this file too, and `just conformance`
// checks the two agree line for line.

import { readFileSync } from "node:fs";

const args: string[] = process.argv.slice(2);
let ignoreCase = false;
let invert = false;
let countOnly = false;
let showNumbers = false;
const rest: string[] = [];
let code = 0;
for (const a of args) {
  // Combined short flags, because `-cv` is one argument to grep and two flags.
  if (a.length > 1 && a.startsWith("-")) {
    for (const c of a.slice(1)) {
      if (c === "i") { ignoreCase = true; }
      else if (c === "v") { invert = true; }
      else if (c === "c") { countOnly = true; }
      else if (c === "n") { showNumbers = true; }
      else {
        console.error("grep: unknown option -" + c);
        process.exit(2);
      }
    }
  } else { rest.push(a); }
}

// With no pattern this demonstrates itself over an embedded corpus rather than
// printing usage and failing. That keeps the example runnable with no argument,
// which is what the sanitiser gate does with every one of them, so the matcher
// is walked under the address and UB sanitisers rather than only the argument
// parsing being.
if (rest.length < 1) {
  const sample = [
    "the quick brown fox",
    "ERROR_42_CODE jumps over",
    "the lazy dog",
    "warn: ERROR_7_CODE again",
  ].join("\n");
  const demo = new RegExp("ERROR_([0-9]+)_CODE", "gm");
  let found = 0;
  demo.lastIndex = 0;
  while (demo.test(sample)) { found = found + 1; }
  console.log("grep: " + found + " matches over " + sample.split("\n").length + " lines");
  console.log("grep: " + new RegExp("^the", "m").test(sample));
} else {

  // The `g` flag, because the scan below walks every match rather than asking
  // about every line. That is the whole algorithm: grep does not cut its input
  // into lines and test each one, it searches the text once and then finds the
  // line around each of the few places that matched. On a 26 MB corpus with 402
  // hits the difference is 400,000 line boundaries and 400,000 tests against one
  // pass and 402 short walks.
  // `m` because grep is line-oriented and this searches the whole text at once:
  // `^` and `$` have to mean where a line begins and ends, not where the file
  // does. Without it `^the` found the one match at byte zero and stopped.
  const re = new RegExp(rest[0]!, ignoreCase ? "gim" : "gm");

  const text: string = rest.length > 1 ? readFileSync(rest[1]!, "utf8") : "";

  let hits = 0;
  let out: string[] = [];

  // Which line a hit is on, counted forward from the last one rather than from
  // the start, so the newlines between two hits are counted once in total.
  let scanned = 0;
  let lineNo = 1;

  // The end of the last line already reported, so two matches on one line count
  // it once.
  let reported = -1;

  re.lastIndex = 0;
  while (re.test(text)) {
    const at = re.lastIndex - 1;
    const start = at < 0 ? 0 : text.lastIndexOf("\n", at) + 1;
    if (start <= reported) { continue; }
    let end = text.indexOf("\n", start);
    if (end < 0) { end = text.length; }
    reported = start;
    if (showNumbers) {
      while (scanned < start) {
        const nl = text.indexOf("\n", scanned);
        if (nl < 0 || nl >= start) { break; }
        lineNo = lineNo + 1;
        scanned = nl + 1;
      }
      scanned = start;
    }
    hits = hits + 1;
    if (!countOnly) {
      out.push(showNumbers ? lineNo + ":" + text.slice(start, end) : text.slice(start, end));
    }
    // Once a line has matched there is nothing more to learn from it, so the scan
    // resumes at the next one rather than at the end of this match. That is what
    // grep does, and without it a line holding several matches costs a pass each:
    // the corpus has 2,745,432 occurrences of `zeta` across 1,886,376 lines.
    const resume = end + 1;
    if (resume > re.lastIndex) { re.lastIndex = resume; }
    else if (re.lastIndex <= start) { re.lastIndex = start + 1; }
  }

  // `-v` is the one option that is about lines rather than matches, so it is the
  // one that still has to look at every line.
  if (invert) {
    hits = 0;
    out = [];
    const lines: string[] = text.split("\n");
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i]!;
      if (i === lines.length - 1 && line === "") { continue; }
      // A `g` pattern carries a cursor, and `test` moves it. Asking about a
      // different string without putting it back starts the next line partway
      // through, which counted 216,420 lines where grep counts 164,203.
      re.lastIndex = 0;
      if (!re.test(line)) {
        hits = hits + 1;
        if (!countOnly) { out.push(showNumbers ? (i + 1) + ":" + line : line); }
      }
    }
  }

  if (countOnly) { console.log(hits); }
  else if (out.length > 0) { console.log(out.join("\n")); }
  code = hits > 0 ? 0 : 1;
}

// The status is set rather than taken at the point it is decided, because
// `process.exit` does not unwind: anything still live where it is called is
// never released, which the sanitiser reads as a leak and is right to.
process.exit(code);
