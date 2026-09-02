// What a run prints. `spec` is node's default and `tap` is the one with a
// specification behind it, so both are here and nothing else is.
//
// The output is built into a string and written at the end rather than as each
// test finishes, which is what node does: a test's own `console.log` lands
// before any of this, because node's reporter is a stream at the far end of a
// pipe. A run that printed as it went would interleave the two differently
// from node and every snapshot of a suite would see it.

import { Node, RAN, SKIPPED, SUITE, TODO } from "./tree.ts";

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
    into.tests += 1;
    if (c.mark === SKIPPED) { into.skipped += 1; continue; }
    if (c.mark === TODO) { into.todo += 1; continue; }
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
  return `${n.failureName}: `;
}

// ------------------------------------------------------------------- spec

/// The reporter node uses when nothing says otherwise.
export function spec(root: Node, totals: Totals, out: string[]): void {
  for (const c of root.children) { specNode(c, out); }
  out.push(`ℹ tests ${totals.tests}\n`);
  out.push(`ℹ suites ${totals.suites}\n`);
  out.push(`ℹ pass ${totals.pass}\n`);
  out.push(`ℹ fail ${totals.fail}\n`);
  out.push(`ℹ cancelled ${totals.cancelled}\n`);
  out.push(`ℹ skipped ${totals.skipped}\n`);
  out.push(`ℹ todo ${totals.todo}\n`);
  out.push(`ℹ duration_ms ${ms(totals.duration)}\n`);
  const failed: Node[] = [];
  collectFailures(root, failed);
  if (failed.length === 0) { return; }
  out.push("\n");
  out.push("✖ failing tests:\n");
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
  if (n.kind === SUITE) {
    out.push(`${indent}▶ ${n.name}\n`);
    for (const c of n.children) { specNode(c, out); }
    const mark = n.passed ? "✔" : "✖";
    out.push(`${indent}${mark} ${n.name} (${ms(n.duration)}ms)\n`);
    for (const d of n.diagnostics) { out.push(`ℹ ${d}\n`); }
    return;
  }
  if (n.mark === SKIPPED) {
    out.push(`${indent}﹣ ${n.name} (${ms(n.duration)}ms) # SKIP\n`);
  } else if (n.mark === TODO) {
    out.push(`${indent}✔ ${n.name} (${ms(n.duration)}ms) # TODO\n`);
  } else if (n.passed) {
    out.push(`${indent}✔ ${n.name} (${ms(n.duration)}ms)\n`);
  } else {
    out.push(`${indent}✖ ${n.name} (${ms(n.duration)}ms)\n`);
  }
  for (const d of n.diagnostics) { out.push(`ℹ ${d}\n`); }
}

function collectFailures(n: Node, into: Node[]): void {
  for (const c of n.children) {
    if (c.kind === SUITE) { collectFailures(c, into); continue; }
    if (!c.passed && c.mark === RAN) { into.push(c); }
  }
}

// -------------------------------------------------------------------- tap

/// TAP version 13, which is the format with a specification to be held to and
/// therefore the one other tools parse.
export function tap(root: Node, totals: Totals, out: string[]): void {
  out.push("TAP version 13\n");
  tapChildren(root, 0, out);
  out.push(`# tests ${totals.tests}\n`);
  out.push(`# suites ${totals.suites}\n`);
  out.push(`# pass ${totals.pass}\n`);
  out.push(`# fail ${totals.fail}\n`);
  out.push(`# cancelled ${totals.cancelled}\n`);
  out.push(`# skipped ${totals.skipped}\n`);
  out.push(`# todo ${totals.todo}\n`);
  out.push(`# duration_ms ${ms(totals.duration)}\n`);
}

function tapChildren(parent: Node, level: number, out: string[]): void {
  const indent = pad(level * 4);
  let i = 0;
  for (const c of parent.children) {
    i += 1;
    out.push(`${indent}# Subtest: ${c.name}\n`);
    if (c.kind === SUITE) { tapChildren(c, level + 1, out); }
    let suffix = "";
    if (c.mark === SKIPPED) { suffix = " # SKIP"; }
    else if (c.mark === TODO) { suffix = " # TODO"; }
    const head = c.passed || c.mark !== RAN ? "ok" : "not ok";
    out.push(`${indent}${head} ${i} - ${c.name}${suffix}\n`);
    out.push(`${indent}  ---\n`);
    out.push(`${indent}  duration_ms: ${ms(c.duration)}\n`);
    out.push(`${indent}  type: '${c.kind === SUITE ? "suite" : "test"}'\n`);
    if (!c.passed && c.mark === RAN) {
      out.push(`${indent}  location: '${c.file}'\n`);
      out.push(`${indent}  failureType: 'testCodeFailure'\n`);
      out.push(`${indent}  error: |-\n`);
      for (const line of c.failure.split("\n")) {
        out.push(`${indent}    ${line}\n`);
      }
      if (c.failureName === "AssertionError") {
        out.push(`${indent}  code: 'ERR_ASSERTION'\n`);
      }
      out.push(`${indent}  name: '${c.failureName}'\n`);
    }
    out.push(`${indent}  ...\n`);
    for (const d of c.diagnostics) { out.push(`${indent}# ${d}\n`); }
  }
  out.push(`${indent}1..${parent.children.length}\n`);
}

// -------------------------------------------------------------------- dot

/// One character a test, which is what a long run wants.
export function dot(root: Node, totals: Totals, out: string[]): void {
  const marks: string[] = [];
  dotWalk(root, marks);
  for (let i = 0; i < marks.length; i++) {
    out.push(marks[i]!);
    if ((i + 1) % 20 === 0) { out.push("\n"); }
  }
  if (marks.length % 20 !== 0) { out.push("\n"); }
  out.push("\n");
  out.push(`${totals.pass} passing (${ms(totals.duration)}ms)\n`);
  if (totals.fail > 0) { out.push(`${totals.fail} failing\n`); }
  if (totals.skipped > 0) { out.push(`${totals.skipped} skipped\n`); }
  if (totals.todo > 0) { out.push(`${totals.todo} todo\n`); }
}

function dotWalk(n: Node, marks: string[]): void {
  for (const c of n.children) {
    if (c.kind === SUITE) { dotWalk(c, marks); continue; }
    marks.push(c.passed || c.mark !== RAN ? "." : "X");
  }
}

