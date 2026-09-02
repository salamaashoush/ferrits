// What a run prints. `spec` is node's default and `tap` is the one with a
// specification behind it, so both are here and nothing else is.
//
// The output is built into a string and written at the end rather than as each
// test finishes, which is what node does: a test's own `console.log` lands
// before any of this, because node's reporter is a stream at the far end of a
// pipe. A run that printed as it went would interleave the two differently
// from node and every snapshot of a suite would see it.

import { CANCELLED, Node, RAN, SKIPPED, SUITE, TODO } from "./tree.ts";
import os from "node:os";

/// What a finished run counted, which is the summary and the exit status.
export class Totals {
  tests: number;
  suites: number;
  pass: number;
  fail: number;
  cancelled: number;
  skipped: number;
  todo: number;
  duration: number;

  constructor() {
    this.tests = 0;
    this.suites = 0;
    this.pass = 0;
    this.fail = 0;
    this.cancelled = 0;
    this.skipped = 0;
    this.todo = 0;
    this.duration = 0;
  }

  add(other: Totals): void {
    this.tests += other.tests;
    this.suites += other.suites;
    this.pass += other.pass;
    this.fail += other.fail;
    this.cancelled += other.cancelled;
    this.skipped += other.skipped;
    this.todo += other.todo;
    this.duration += other.duration;
  }
}

/// Everything a run counted, walked once.
export function tally(root: Node, into: Totals): void {
  for (const c of root.children) {
    if (c.kind === SUITE) {
      into.suites += 1;
      if (!c.passed) { into.fail += 1; }
      tally(c, into);
      continue;
    }
    // A test with subtests is counted as a test and its children are counted
    // too, which is what node answers: `t.test` inside a body makes children
    // without making a suite, and `suites` stays where it was.
    into.tests += 1;
    if (c.branch()) { tally(c, into); }
    if (c.mark === SKIPPED) { into.skipped += 1; continue; }
    if (c.mark === TODO) { into.todo += 1; continue; }
    // A test that was given up on is neither a pass nor a failure to node,
    // which counts it apart and still exits non-zero for it.
    if (c.mark === CANCELLED) { into.cancelled += 1; continue; }
    if (c.passed) { into.pass += 1; } else { into.fail += 1; }
  }
}

function pad(n: number): string {
  return " ".repeat(n);
}

/// A duration as node spells one.
///
/// Node measures in whole nanoseconds and divides, so what it prints has six
/// decimal places at most. The clock here is finer than that; rounding to
/// node's resolution is what keeps a diff of two runs about the numbers rather
/// than about how many digits each engine happens to carry.
function ms(d: number): string {
  return `${Math.round(d * 1000000) / 1000000}`;
}

/// The first line of a failure, as node writes it: the error's own name, and
/// the code beside it where an assertion is what failed.
function failureHead(n: Node): string {
  if (n.failureName === "AssertionError") {
    return `AssertionError [ERR_ASSERTION]: `;
  }
  // Nothing that was not an `Error` has a name to print: node inspects the
  // value and writes that alone.
  if (n.failureName === "") { return ""; }
  return `${n.failureName}: `;
}

// ------------------------------------------------------------------- spec

/// One file's worth of lines, written as soon as that file has finished.
///
/// Per file rather than per run, because node runs each file in a process of
/// its own and prints what that file said before starting the next: a test's
/// own `console.log` lands between the report of the file before it and the
/// report of its own. One process running every file has to put the lines in
/// the same places or a suite that prints reads differently under the two.
export function specGroup(children: Node[], out: string[]): void {
  for (const c of children) { specNode(c, out); }
}

/// The counts, once, under everything.
export function specSummary(totals: Totals, out: string[]): void {
  out.push(`ℹ tests ${totals.tests}\n`);
  out.push(`ℹ suites ${totals.suites}\n`);
  out.push(`ℹ pass ${totals.pass}\n`);
  out.push(`ℹ fail ${totals.fail}\n`);
  out.push(`ℹ cancelled ${totals.cancelled}\n`);
  out.push(`ℹ skipped ${totals.skipped}\n`);
  out.push(`ℹ todo ${totals.todo}\n`);
  out.push(`ℹ duration_ms ${ms(totals.duration)}\n`);
}

/// What node prints under the summary for each test that failed.
export function specFailures(failed: Node[], out: string[]): void {
  for (const f of failed) {
    out.push("\n");
    out.push(`test at ${f.file}\n`);
    out.push(`✖ ${f.name} (${ms(f.duration)}ms)\n`);
    const lines = (failureHead(f) + f.failure).split("\n");
    for (const line of lines) {
      out.push(line === "" ? "  \n" : `  ${line}\n`);
    }
  }
}

function specNode(n: Node, out: string[]): void {
  const indent = pad(n.depth() * 2);
  // `t.log` prints above the result and `t.diagnostic` below it. Both read
  // `ℹ`; the position is the whole difference and it is node's.
  for (const l of n.logs) { out.push(`ℹ ${l}\n`); }
  if (n.branch()) {
    out.push(`${indent}▶ ${n.name}\n`);
    for (const c of n.children) { specNode(c, out); }
    const mark = n.passed ? "✔" : "✖";
    out.push(`${indent}${mark} ${n.name} (${ms(n.duration)}ms)\n`);
    for (const d of n.diagnostics) { out.push(`ℹ ${d}\n`); }
    return;
  }
  out.push(`${indent}${resultOf(n)} ${n.name} (${ms(n.duration)}ms)${suffixOf(n)}\n`);
  for (const d of n.diagnostics) { out.push(`ℹ ${d}\n`); }
}

/// The glyph in front of a leaf. A skipped one is `﹣` and everything that
/// counted as a pass, including a todo and an expected failure, is `✔`.
function resultOf(n: Node): string {
  if (n.mark === SKIPPED) { return "﹣"; }
  if (n.mark === CANCELLED) { return "✖"; }
  if (n.mark === TODO || n.passed) { return "✔"; }
  return "✖";
}

/// What node writes after the duration.
function suffixOf(n: Node): string {
  if (n.mark === SKIPPED) { return " # SKIP"; }
  if (n.mark === TODO) { return " # TODO"; }
  if (n.expected) { return " # EXPECTED FAILURE"; }
  return "";
}

export function collectFailures(n: Node, into: Node[]): void {
  for (const c of n.children) {
    // A branch that failed because a child did is not listed again: node
    // reports the leaf and nothing above it. One that failed on its own,
    // which is a hook that threw, has a message of its own and is.
    if (c.branch()) {
      if (c.failure !== "") { into.push(c); }
      collectFailures(c, into);
      continue;
    }
    if (!c.passed && (c.mark === RAN || c.mark === CANCELLED)) { into.push(c); }
  }
}

// -------------------------------------------------------------------- tap

/// One file's worth of TAP, numbered on from wherever the last one stopped.
/// The number it answers is what the run's own plan is written from.
export function tapGroup(children: Node[], from: number, out: string[]): number {
  let i = from;
  for (const c of children) {
    i += 1;
    tapNode(c, i, 0, out);
  }
  return i;
}

/// The plan and the counts, once, under everything.
export function tapSummary(totals: Totals, plan: number, out: string[]): void {
  out.push(`1..${plan}\n`);
  out.push(`# tests ${totals.tests}\n`);
  out.push(`# suites ${totals.suites}\n`);
  out.push(`# pass ${totals.pass}\n`);
  out.push(`# fail ${totals.fail}\n`);
  out.push(`# cancelled ${totals.cancelled}\n`);
  out.push(`# skipped ${totals.skipped}\n`);
  out.push(`# todo ${totals.todo}\n`);
  out.push(`# duration_ms ${ms(totals.duration)}\n`);
}

function tapNode(c: Node, i: number, level: number, out: string[]): void {
  const indent = pad(level * 4);
  out.push(`${indent}# Subtest: ${c.name}\n`);
  if (c.branch()) {
    let k = 0;
    for (const g of c.children) {
      k += 1;
      tapNode(g, k, level + 1, out);
    }
    out.push(`${pad((level + 1) * 4)}1..${c.children.length}\n`);
  }
  const suffix = suffixOf(c);
  const head = c.passed || (c.mark !== RAN && c.mark !== CANCELLED) ? "ok" : "not ok";
  out.push(`${indent}${head} ${i} - ${c.name}${suffix}\n`);
  out.push(`${indent}  ---\n`);
  out.push(`${indent}  duration_ms: ${ms(c.duration)}\n`);
  out.push(`${indent}  type: '${c.kind === SUITE ? "suite" : "test"}'\n`);
  if (!c.passed && (c.mark === RAN || c.mark === CANCELLED)) {
    out.push(`${indent}  location: '${c.file}'\n`);
    out.push(`${indent}  failureType: 'testCodeFailure'\n`);
    // A message that fits on one line is a scalar and a longer one is a
    // block, which is what node writes and what a YAML reader on the far end
    // expects: an assertion's message carries the comparison and is several
    // lines, and an ordinary `throw` is one.
    if (c.failure.indexOf("\n") < 0) {
      out.push(`${indent}  error: '${c.failure}'\n`);
    } else {
      out.push(`${indent}  error: |-\n`);
      for (const line of c.failure.split("\n")) {
        out.push(`${indent}    ${line}\n`);
      }
    }
    if (c.failureName === "AssertionError") {
      out.push(`${indent}  code: 'ERR_ASSERTION'\n`);
      out.push(`${indent}  name: '${c.failureName}'\n`);
    } else if (c.failureName !== "") {
      // Anything else that came out of a body is a failure of the test
      // rather than of an assertion, which is the code node gives it.
      out.push(`${indent}  code: 'ERR_TEST_FAILURE'\n`);
    }
  }
  out.push(`${indent}  ...\n`);
  for (const l of c.logs) { out.push(`${indent}# ${l}\n`); }
  for (const d of c.diagnostics) { out.push(`${indent}# ${d}\n`); }
}

// ------------------------------------------------------------------ junit
//
// What a CI reads. Node's own shape, read off `--test-reporter=junit`: tabs,
// `time` in seconds rather than milliseconds, a `<testsuite>` per `describe`
// and a bare `<testcase>` for anything at the top level. The `<failure>` body
// is node's whole inspected error there and the message here, which is the
// stack this compiler does not have and `ROADMAP.md` names.

/// The five characters an attribute may not carry, and the newline a message
/// often does.
function xml(text: string): string {
  let out = "";
  for (const ch of text) {
    // `>` is left alone, which is what node does: it is only special inside a
    // `]]>` and an attribute may carry one.
    if (ch === "&") { out += "&amp;"; }
    else if (ch === "<") { out += "&lt;"; }
    else if (ch === '"') { out += "&quot;"; }
    else if (ch === "\n") { out += "&#10;"; }
    else { out += ch; }
  }
  return out;
}

/// Node writes seconds here where every other reporter writes milliseconds.
function secs(d: number): string {
  return `${Math.round(d * 1000) / 1000000}`;
}

export function junitGroup(children: Node[], out: string[]): void {
  for (const c of children) { junitNode(c, 1, out); }
}

function junitNode(c: Node, level: number, out: string[]): void {
  const tab = "\t".repeat(level);
  for (const l of c.logs) { out.push(`${tab}<!-- ${xml(l)} -->\n`); }
  // Node's `classname` is every enclosing suite joined by a dot, and `test`
  // for anything at the top level.
  const cls = classOf(c);
  if (c.branch()) {
    // Node counts this suite's own children and not what is under them: a
    // suite holding one nested suite reports `tests="1"`, whatever that
    // nested one holds.
    let failures = 0;
    let skipped = 0;
    for (const g of c.children) {
      if (g.mark === SKIPPED) { skipped += 1; }
      else if (!g.passed && (g.mark === RAN || g.mark === CANCELLED)) { failures += 1; }
    }
    out.push(
      `${tab}<testsuite name="${xml(c.name)}" time="${secs(c.duration)}" disabled="0" ` +
        `errors="0" tests="${c.children.length}" failures="${failures}" ` +
        `skipped="${skipped}" timestamp="${new Date().toISOString()}" ` +
        `hostname="${xml(os.hostname())}">\n`,
    );
    for (const g of c.children) { junitNode(g, level + 1, out); }
    out.push(`${tab}</testsuite>\n`);
    return;
  }
  const head =
    `${tab}<testcase name="${xml(c.name)}" time="${secs(c.duration)}" ` +
    `classname="${xml(cls)}" file="${xml(c.file)}"`;
  // Node writes a `<skipped>` for a todo as well, under its own type.
  if (c.mark === SKIPPED || c.mark === TODO) {
    const kind = c.mark === TODO ? "todo" : "skipped";
    out.push(`${head}>\n`);
    out.push(`${tab}\t<skipped type="${kind}" message="true"/>\n`);
    out.push(`${tab}</testcase>\n`);
    return;
  }
  if (!c.passed && (c.mark === RAN || c.mark === CANCELLED)) {
    out.push(`${head} failure="${xml(c.failure)}">\n`);
    // Node keeps the trailing newline in the `failure` attribute above and
    // trims it here. Two spellings of one string, and both are its.
    let trimmed = c.failure;
    while (trimmed.endsWith("\n")) { trimmed = trimmed.slice(0, trimmed.length - 1); }
    out.push(
      `${tab}\t<failure type="testCodeFailure" message="${xml(trimmed)}">\n`,
    );
    out.push(`${tab}\t</failure>\n`);
    out.push(`${tab}</testcase>\n`);
    return;
  }
  out.push(`${head}/>\n`);
  // A log or a diagnostic is a comment here, which is the only place a JUnit
  // document has for one.
  for (const d of c.diagnostics) { out.push(`${tab}<!-- ${xml(d)} -->\n`); }
}

/// Every enclosing suite joined by a dot, and `test` where there are none.
function classOf(n: Node): string {
  const parts: string[] = [];
  let at: Node | null = n.parent;
  while (at !== null && at.name !== "") {
    parts.push(at.name);
    at = at.parent;
  }
  if (parts.length === 0) { return "test"; }
  let out = "";
  for (let i = parts.length - 1; i >= 0; i--) {
    out = out === "" ? parts[i]! : out + "." + parts[i]!;
  }
  return out;
}

/// The counts, as the comments node closes the document with.
export function junitSummary(totals: Totals, out: string[]): void {
  out.push(`\t<!-- tests ${totals.tests} -->\n`);
  out.push(`\t<!-- suites ${totals.suites} -->\n`);
  out.push(`\t<!-- pass ${totals.pass} -->\n`);
  out.push(`\t<!-- fail ${totals.fail} -->\n`);
  out.push(`\t<!-- cancelled ${totals.cancelled} -->\n`);
  out.push(`\t<!-- skipped ${totals.skipped} -->\n`);
  out.push(`\t<!-- todo ${totals.todo} -->\n`);
  out.push(`\t<!-- duration_ms ${ms(totals.duration)} -->\n`);
  out.push("</testsuites>\n");
}

// -------------------------------------------------------------------- dot

/// One character a test, which is what a long run wants.
export function dotGroup(children: Node[], out: string[]): void {
  const marks: string[] = [];
  for (const c of children) { dotOne(c, marks); }
  for (const m of marks) { out.push(m); }
}

export function dotSummary(totals: Totals, out: string[]): void {
  out.push("\n\n");
  out.push(`${totals.pass} passing (${ms(totals.duration)}ms)\n`);
  if (totals.fail > 0) { out.push(`${totals.fail} failing\n`); }
  if (totals.skipped > 0) { out.push(`${totals.skipped} skipped\n`); }
  if (totals.todo > 0) { out.push(`${totals.todo} todo\n`); }
}

function dotOne(c: Node, marks: string[]): void {
  if (c.branch()) {
    for (const g of c.children) { dotOne(g, marks); }
    return;
  }
  marks.push(c.passed || c.mark !== RAN ? "." : "X");
}

