// `node:test`, compiled with the tests that import it.
//
// The registration surface, the walk over what it built, and the flags that
// select part of it. A test file is a tree of closures and a run is a walk over
// that tree, which is a data structure and not a syscall: `CLAUDE.md` is where
// that decision is written down and `lib/@ferrits/tui/` is the other surface it made.
//
// **The parallelism is above this file.** `ferrits test` compiles every
// discovered file into one binary and runs that binary once per shard, so the
// files divide across processes that start in under a millisecond and there is
// no engine to boot in any of them. Inside a shard the order is node's: a
// suite's children run one at a time unless something asks for more, because a
// suite that reordered itself would print differently from node for no reason
// a test author asked for.

export { TestContext, TestAssert, SuiteContext } from "./tree.ts";
export { MockTracker, mock } from "./mock.ts";

import {
  Body, CANCELLED, Hook, Node, RAN, SKIPPED, SUITE, TEST, TODO, SuiteContext,
  TestContext, setWorker,
} from "./tree.ts";
import {
  Totals, collectFailures, dotGroup, dotSummary, junitGroup, junitSummary,
  specFailures, specGroup, specSummary, tally, tapGroup, tapSummary,
} from "./report.ts";
import { flushAll, setResolve } from "./snapshot.ts";

// ---------------------------------------------------------- the registry

const root = new Node("", SUITE, null, null);
let current: Node = root;
/// The context of the test that is running, which `getTestContext` answers and
/// `expectFailure` hangs its subtest on. There is one because the walk is one
/// task: a body runs to its next `await` before any other does.
let running: TestContext | null = null;
let scheduled = false;
/// Where the file stamp starts from, so `__file` marks only what the file that
/// just finished evaluating registered.
let stamped = 0;
/// Every node in registration order, which is what `__file` walks and what a
/// shard is divided on.
const registered: Node[] = [];

function place(n: Node): void {
  current.children.push(n);
  registered.push(n);
}

/// The scheduling node's runner does for itself: a file that registers a test
/// runs it, exactly as `node a.test.js` does without `--test`.
function schedule(): void {
  if (scheduled) { return; }
  scheduled = true;
  queueMicrotask((): void => { void start(); });
}

// The wrapping is written out at each registration rather than shared through
// a helper, and that is not repetition for its own sake.
//
// A helper taking `(t: TestContext) => void` would be compiled once, and an
// `async` body passed to it is assignable to that type: the promise would be
// laundered into a `void` on the way in and the `await` inside the helper
// would have nothing left to wait for. The registration bodies are compiled
// once per overload, so an `await` written there waits for the promise the
// caller actually wrote.
//
// It is the mistake this file made first, and it hides: a test whose
// assertions all run before its first `await` still passes, so every fixture
// here agreed with node while an assertion after an `await` was invisible.
// `tests/testrunner/awaited.test.ts` is the one that fails without this.

// ------------------------------------------------------------ the surface
//
// Two signatures each, one for a body that answers and one that does not.
// `void | Promise<void>` is one type in TypeScript and two here, and an
// overload set is how a program says both: the body is compiled once per
// signature, which is also what checks that each of them is true.

/// `test(name[, fn])`. A test with no body passes, which is node's.
///
/// **The promise-returning signature is declared first, and the order is
/// load-bearing.** Overload resolution takes the first candidate the arguments
/// fit, and an `async` arrow fits `(t) => void` too: a function answering
/// something is assignable to one answering nothing. Declared the other way
/// round, every `async` body was compiled under the `void` signature, the
/// `await` in the implementation had a `void` to wait for, and the promise was
/// dropped on the floor. A test whose assertions all ran before its first
/// `await` still passed, so nothing here noticed until
/// `tests/testrunner/awaited.test.ts` asked one to fail after one.
export function test(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function test(name: string, fn?: (t: TestContext) => void): void;
export function test(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  // A test with no body passes: node reports one as `✔` and counts it, which
  // is what `node --test` answers rather than what reading about `todo`
  // suggests.
  const n = new Node(name, TEST, null, current);
  if (fn !== undefined) {
    const f = fn;
    n.body = async (t: TestContext): Promise<void> => { await f(t); };
  }
  place(n);
}

/// node calls this an alias and means it: `it` and `test` are one function.
export function it(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function it(name: string, fn?: (t: TestContext) => void): void;
export function it(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, TEST, null, current);
  if (fn !== undefined) {
    const f = fn;
    n.body = async (t: TestContext): Promise<void> => { await f(t); };
  }
  place(n);
}

/// `describe(name, fn)`. The body runs now and the tests in it run later,
/// which is the order node uses and the reason a `describe` may compute the
/// names it registers.
export function describe(name: string, fn?: (s: SuiteContext) => Promise<void>): void;
export function describe(name: string, fn?: (s: SuiteContext) => void): void;
export function describe(name: string, fn?: (s: SuiteContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, SUITE, null, current);
  place(n);
  if (fn === undefined) { n.mark = TODO; return; }
  const outer = current;
  current = n;
  // Registration is what a suite body does, and everything it registers has to
  // be in place before the walk starts. A body that answers a promise has
  // registered whatever it registered synchronously; what is left of it is
  // work the suite did not need, so it is not awaited here and node does not
  // await it either.
  fn(new SuiteContext(n));
  current = outer;
}

/// node's other name for `describe`, and the same body: a cast between the
/// two callback shapes is not one this compiler makes, so the registration is
/// written out rather than forwarded.
export function suite(name: string, fn?: (s: SuiteContext) => Promise<void>): void;
export function suite(name: string, fn?: (s: SuiteContext) => void): void;
export function suite(name: string, fn?: (s: SuiteContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, SUITE, null, current);
  place(n);
  if (fn === undefined) { n.mark = TODO; return; }
  const outer = current;
  current = n;
  fn(new SuiteContext(n));
  current = outer;
}

/// A test node registers and does not run.
export function skip(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function skip(name: string, fn?: (t: TestContext) => void): void;
export function skip(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, TEST, null, current);
  if (fn !== undefined) {
    const f = fn;
    n.body = async (t: TestContext): Promise<void> => { await f(t); };
  }
  n.mark = SKIPPED;
  place(n);
}

/// A test that runs and does not count against the run, which is node's:
/// `todo` calls the body and reports whatever it did as `# TODO`.
export function todo(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function todo(name: string, fn?: (t: TestContext) => void): void;
export function todo(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, TEST, null, current);
  if (fn !== undefined) {
    const f = fn;
    n.body = async (t: TestContext): Promise<void> => { await f(t); };
  }
  n.mark = TODO;
  place(n);
}

/// Marked to run on its own. Node needs `--test-only` before it means
/// anything, and so does this: without the flag `only` is an ordinary test,
/// which is what node answers and not what its documentation implies.
export function only(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function only(name: string, fn?: (t: TestContext) => void): void;
export function only(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, TEST, null, current);
  if (fn !== undefined) {
    const f = fn;
    n.body = async (t: TestContext): Promise<void> => { await f(t); };
  }
  n.only = true;
  place(n);
}

export function before(fn: () => Promise<void>): void;
export function before(fn: () => void): void;
export function before(fn: () => void | Promise<void>): void {
  const f = fn;
  current.before.push(async (): Promise<void> => { await f(); });
}

export function after(fn: () => Promise<void>): void;
export function after(fn: () => void): void;
export function after(fn: () => void | Promise<void>): void {
  const f = fn;
  current.after.push(async (): Promise<void> => { await f(); });
}

export function beforeEach(fn: () => Promise<void>): void;
export function beforeEach(fn: () => void): void;
export function beforeEach(fn: () => void | Promise<void>): void {
  const f = fn;
  current.beforeEach.push(async (): Promise<void> => { await f(); });
}

export function afterEach(fn: () => Promise<void>): void;
export function afterEach(fn: () => void): void;
export function afterEach(fn: () => void | Promise<void>): void {
  const f = fn;
  current.afterEach.push(async (): Promise<void> => { await f(); });
}

// -------------------------------------------------------------- the flags

class Options {
  reporter: string;
  pattern: string;
  onlyMode: boolean;
  concurrency: number;
  timeout: number;
  shard: number;
  shards: number;
  /// Whether a shard was named at all, which is what `t.workerId` answers
  /// about: a file run on its own is in no shard and node's is `undefined`
  /// there too.
  sharded: boolean;
  /// The block of the file list this shard owns, where the parent named one
  /// outright rather than asking for an equal share.
  lo: number;
  hi: number;
  ranged: boolean;
  /// Set by `ferrits test` when this process is one of several: the summary is
  /// left to the parent, which sums what every shard counted.
  child: boolean;

  constructor() {
    this.reporter = "spec";
    this.pattern = "";
    this.onlyMode = false;
    this.concurrency = 1;
    this.timeout = 0;
    this.shard = 0;
    this.shards = 1;
    this.sharded = false;
    this.lo = 0;
    this.hi = 0;
    this.ranged = false;
    this.child = false;
  }
}

function valueOf(arg: string, name: string): string {
  return arg.slice(name.length + 1);
}

function options(): Options {
  const o = new Options();
  for (const arg of process.argv) {
    if (arg.startsWith("--test-reporter=")) { o.reporter = valueOf(arg, "--test-reporter"); }
    else if (arg.startsWith("--test-name-pattern=")) { o.pattern = valueOf(arg, "--test-name-pattern"); }
    else if (arg === "--test-only") { o.onlyMode = true; }
    else if (arg.startsWith("--test-concurrency=")) {
      o.concurrency = Number(valueOf(arg, "--test-concurrency"));
    } else if (arg.startsWith("--test-timeout=")) {
      o.timeout = Number(valueOf(arg, "--test-timeout"));
    } else if (arg.startsWith("--test-shard=")) {
      const both = valueOf(arg, "--test-shard").split("/");
      if (both.length === 2) {
        o.shard = Number(both[0]!);
        o.shards = Number(both[1]!);
        o.sharded = true;
      }
    } else if (arg.startsWith("--test-shard-range=")) {
      // The parent's own way of naming a shard, which `--test-shard=i/n`
      // cannot: equal blocks divide the files evenly and the work is not
      // even. What it passes instead is the block itself, chosen from what
      // the last run measured.
      const both = valueOf(arg, "--test-shard-range").split(":");
      if (both.length === 2) {
        o.lo = Number(both[0]!);
        o.hi = Number(both[1]!);
        o.ranged = true;
      }
    } else if (arg === "--test-shard-child") {
      o.child = true;
    }
  }
  return o;
}

// --------------------------------------------------------------- the walk

/// Whether this node survives the flags: the shard it lands in, the name
/// pattern, and `--test-only`.
function selected(n: Node, o: Options, anyOnly: boolean): boolean {
  // The shard divides the files, so it decides for a suite exactly as it does
  // for a test: a suite belonging to another shard is not run here and not
  // reported here either, or every shard would print an empty copy of it.
  // Contiguous blocks rather than every n-th file, which is what node's own
  // `--test-shard` does. The difference is the order the output comes out in:
  // with blocks, concatenating the shards is the file order a single run would
  // have used, so a sharded report is the unsharded one and a test's own
  // `console.log` lands where node puts it. Round-robin exists to balance a CI
  // matrix across machines, and blocks balance as well for the case this has:
  // files of the same order of size on one machine.
  if (!mine(n, o)) { return false; }
  // `--test-only` for the run, or `t.runOnly(true)` for one node's children.
  const onlyHere = n.parent !== null && n.parent.runOnlyHere;
  if ((o.onlyMode && anyOnly) || onlyHere) {
    if (n.kind === TEST && !n.only && !hasOnlyAncestor(n)) { return false; }
  }
  if (o.pattern !== "" && n.kind === TEST) {
    // Compiled once for the run. Built here it was compiled again for every
    // node the walk looked at, which is a parse and an allocation per test.
    if (pattern !== null && !pattern.test(n.full())) { return false; }
  }
  return true;
}

/// Whether this shard is the one that owns the node's file.
function mine(n: Node, o: Options): boolean {
  if (!o.ranged && o.shards <= 1) { return true; }
  const i = fileList.indexOf(n.file);
  const at = i < 0 ? 0 : i;
  if (o.ranged) { return at >= o.lo && at < o.hi; }
  const lo = Math.floor(((o.shard - 1) * fileList.length) / o.shards);
  const hi = Math.floor((o.shard * fileList.length) / o.shards);
  return at >= lo && at < hi;
}

function hasOnlyAncestor(n: Node): boolean {
  let at: Node | null = n.parent;
  while (at !== null) {
    if (at.only) { return true; }
    at = at.parent;
  }
  return false;
}

function anyOnlyIn(n: Node): boolean {
  for (const c of n.children) {
    if (c.only) { return true; }
    if (anyOnlyIn(c)) { return true; }
  }
  return false;
}

/// Every `beforeEach` from the root down to this node's parent, outermost
/// first, which is the order node runs them in.
function eachHooks(n: Node, before: boolean): Hook[] {
  const chain: Node[] = [];
  let at: Node | null = n.parent;
  while (at !== null) {
    chain.push(at);
    at = at.parent;
  }
  const out: Hook[] = [];
  for (let i = chain.length - 1; i >= 0; i--) {
    const from = before ? chain[i]!.beforeEach : chain[i]!.afterEach;
    for (const h of from) { out.push(h); }
  }
  return out;
}

/// A promise that answers once `ms` has passed, for the race a timeout is.
/// Named for what it reports rather than for the wait, `after` being one of
/// the hooks this module exports.
function elapsed(ms: number): Promise<boolean> {
  return new Promise<boolean>((resolve): void => {
    setTimeout((): void => { resolve(true); }, ms);
  });
}

async function runTest(n: Node, o: Options): Promise<void> {
  const started = performance.now();
  if (n.mark === SKIPPED || n.body === null) {
    n.finished = true;
    n.duration = performance.now() - started;
    return;
  }
  const ctx = new TestContext(n, (child: Node): Promise<void> => runOne(child, o));
  const outer = running;
  running = ctx;
  let threw = false;
  try {
    for (const h of eachHooks(n, true)) { await h(); }
    const body = n.body;
    if (o.timeout > 0) {
      // A race rather than an interruption. Node cancels the test and this
      // cannot: a body that has started keeps running, because there is no way
      // to unwind a closure from outside it. What the race buys is the thing
      // the flag is for, a run that finishes: a test hung on a descriptor
      // stops holding the walk up and everything after it still runs. A body
      // hung in a loop that never yields is the case this cannot see, and the
      // shard deadline in `ferrits test` is what covers that one.
      const raced = await Promise.race([
        (async (): Promise<boolean> => { await body(ctx); return false; })(),
        elapsed(o.timeout),
      ]);
      if (raced) {
        n.mark = CANCELLED;
        n.passed = false;
        n.failureName = "";
        n.failure = `'test timed out after ${o.timeout}ms'`;
      }
    } else {
      await body(ctx);
    }
    if (n.mark !== CANCELLED && n.planned > 0 && n.planned !== n.asserted) {
      n.passed = false;
      n.failureName = "Error";
      n.failure = `plan expected ${n.planned} assertions but ${n.asserted} ran`;
    }
  } catch (e) {
    threw = true;
    n.passed = false;
    if (e instanceof Error) {
      n.failureName = e.name;
      n.failure = e.message;
      n.err = e;
    } else {
      // Not an `Error`, so there is no name to print in front of it: node
      // inspects the value and writes that alone, which for a string is the
      // quoted form. Quoted here rather than through `util.inspect`, whose
      // walk is emitted from the value's type and has none to read in a
      // `catch`.
      n.failureName = "";
      n.failure = typeof e === "string" ? `'${e}'` : String(e);
    }
  }
  // The hooks that owe running whatever the body did. Node runs `after` and
  // `afterEach` for a test that failed, which is what makes them the place to
  // close a file the body opened.
  try {
    for (const h of n.after) { await h(); }
    for (const h of eachHooks(n, false)) { await h(); }
  } catch (e) {
    if (n.passed) {
      n.passed = false;
      n.failureName = e instanceof Error ? e.name : "Error";
      n.failure = e instanceof Error ? e.message : String(e);
    }
  }
  // A body `expectFailure` made is one whose throwing is the point, so the
  // two answers are the other way round.
  if (n.expected) {
    n.passed = threw;
    if (threw) {
      n.failure = "";
      n.failureName = "";
      n.err = null;
    } else {
      // Node throws this as a string rather than an `Error`, so it prints
      // quoted and with no name in front of it.
      n.failureName = "";
      n.failure = "'test was expected to fail but passed'";
    }
  }
  running = outer;
  n.finished = true;
  n.duration = performance.now() - started;
}

/// Settled once for the run rather than per suite: both answers are about the
/// whole tree, and asking them at every level made the walk quadratic in the
/// number of nodes.
let anyOnly = false;
let fileList: string[] = [];
let pattern: RegExp | null = null;

async function runSuite(n: Node, o: Options): Promise<void> {
  const started = performance.now();
  const live: Node[] = [];
  for (const c of n.children) {
    if (!selected(c, o, anyOnly)) { continue; }
    live.push(c);
  }
  // A suite with nothing left to run runs no hooks either. Node does not
  // reach a file's `before` when a name pattern took every test in it, and a
  // `before` that opened a database for tests that are not going to run is the
  // difference a program can see.
  if (live.length === 0) {
    n.children = [];
    n.duration = performance.now() - started;
    return;
  }
  try {
    n.beforeRan = true;
    for (const h of n.before) { await h(); }
  } catch (e) {
    n.passed = false;
    n.failure = e instanceof Error ? e.message : String(e);
    n.duration = performance.now() - started;
    return;
  }
  const width = n.concurrency > 0 ? n.concurrency : o.concurrency;
  if (width <= 1) {
    for (const c of live) { await runOne(c, o); }
  } else {
    let i = 0;
    while (i < live.length) {
      const batch: Promise<void>[] = [];
      let k = 0;
      while (k < width && i < live.length) {
        batch.push(runOne(live[i]!, o));
        i += 1;
        k += 1;
      }
      await Promise.all(batch);
    }
  }
  try {
    for (const h of n.after) { await h(); }
  } catch (e) {
    n.passed = false;
    n.failureName = e instanceof Error ? e.name : "Error";
    n.failure = e instanceof Error ? e.message : String(e);
  }
  // A suite every one of whose tests the flags took away is not a suite this
  // run has anything to say about: node reports nothing for a file it did not
  // run, and a name pattern that matches nothing inside one is the same
  // question asked one level down.
  const kept: Node[] = [];
  for (const c of live) {
    if (c.kind === SUITE && c.children.length === 0) { continue; }
    if (!c.passed) { n.passed = false; }
    kept.push(c);
  }
  n.children = kept;
  n.duration = performance.now() - started;
}

async function runOne(n: Node, o: Options): Promise<void> {
  if (n.kind === SUITE) { await runSuite(n, o); return; }
  await runTest(n, o);
}

/// The files in the order they registered anything, which is the order the
/// generated entry imported them in and so the order a shard divides on.
function fileOrder(): string[] {
  const seen: string[] = [];
  for (const n of registered) {
    if (n.file !== "" && seen.indexOf(n.file) < 0) { seen.push(n.file); }
  }
  return seen;
}

async function start(): Promise<void> {
  const o = options();
  // A file run on its own: nothing generated an entry for it, so the only file
  // there is, is the program.
  const self = selfPath();
  for (const n of registered) { if (n.file === "") { n.file = self; } }

  if (o.sharded) { setWorker(o.shard); }
  anyOnly = o.onlyMode && anyOnlyIn(root);
  fileList = fileOrder();
  pattern = o.pattern === "" ? null : new RegExp(o.pattern);

  const began = performance.now();
  const write = (parts: string[]): void => { process.stdout.write(parts.join("")); };
  if (o.reporter === "tap" && !o.child) { write(["TAP version 13\n"]); }
  if (o.reporter === "junit" && !o.child) {
    write(['<?xml version="1.0" encoding="utf-8"?>\n<testsuites>\n']);
  }

  // One file at a time, reported as soon as it finishes. Node runs each file
  // in a process of its own and prints what it said before starting the next,
  // so a suite whose tests print reads the same under both only if the lines
  // go out in this order.
  const groups = byFile();
  const done: Node[] = [];
  let plan = 0;
  for (const g of groups) {
    const holder = new Node("", SUITE, null, null);
    holder.children = g;
    // Which file this shard is about to run, so a parent whose shard dies
    // knows which one to report. Node names the file because it runs one per
    // process; one process running several has to say. Only the files this
    // shard owns: another shard's are that shard's to announce.
    if (o.child && g.length > 0 && mine(g[0]!, o)) {
      process.stdout.write(`##ferrits-file ${g[0]!.file}\n`);
    }
    const fileBegan = performance.now();
    await runSuite(holder, o);
    // What this file cost, for the parent to keep. A shard is a block of the
    // file list and the blocks are chosen from these, so files divide by the
    // work in them rather than by how many there are.
    if (o.child && g.length > 0 && mine(g[0]!, o)) {
      process.stdout.write(
        `##ferrits-time ${performance.now() - fileBegan} ${g[0]!.file}\n`,
      );
    }
    // A file this shard owns and whose tests the flags all took away is
    // reported as the file: node runs each one as a subtest of its own and
    // says so where there is nothing under it to say instead. A file another
    // shard owns is that shard's to report and is silent here.
    if (holder.children.length === 0 && g.length > 0 && mine(g[0]!, o)) {
      const f = new Node(g[0]!.file, TEST, null, null);
      f.file = g[0]!.file;
      holder.children = [f];
    }
    const lines: string[] = [];
    if (o.reporter === "tap") { plan = tapGroup(holder.children, plan, lines); }
    else if (o.reporter === "dot") { dotGroup(holder.children, lines); }
    else if (o.reporter === "junit") { junitGroup(holder.children, lines); }
    else { specGroup(holder.children, lines); }
    write(lines);
    for (const c of holder.children) { done.push(c); }
  }
  root.children = done;

  // Written back once, after every test that took one has run.
  flushAll();

  const totals = new Totals();
  tally(root, totals);
  totals.duration = performance.now() - began;
  const failed: Node[] = [];
  collectFailures(root, failed);

  if (o.child) {
    // One shard of a run somebody else is summing. The lines above were this
    // shard's to write; the counts go over as one line the parent strips, and
    // the failures after it, so the summary can land between the two the way
    // node puts it.
    process.stdout.write(
      `##ferrits-counts ${totals.tests} ${totals.suites} ${totals.pass} ` +
        `${totals.fail} ${totals.skipped} ${totals.todo} ${totals.duration} ` +
        `${plan} ${totals.cancelled}\n`,
    );
    if (failed.length > 0) {
      const lines: string[] = [];
      specFailures(failed, lines);
      process.stdout.write("##ferrits-failures\n");
      process.stdout.write(lines.join(""));
    }
  } else {
    const tail: string[] = [];
    if (o.reporter === "tap") { tapSummary(totals, plan, tail); }
    else if (o.reporter === "dot") { dotSummary(totals, tail); }
    else if (o.reporter === "junit") { junitSummary(totals, tail); }
    else { specSummary(totals, tail); }
    if (o.reporter === "spec" && failed.length > 0) {
      tail.push("\n");
      tail.push("✖ failing tests:\n");
      specFailures(failed, tail);
    }
    write(tail);
  }
  // A test that was given up on is not a failure and is not a pass either;
  // node exits non-zero for one, which is what a CI reads.
  if (totals.fail > 0 || totals.cancelled > 0) { process.exitCode = 1; }
}

/// The registered nodes grouped by the file that registered them, in the
/// order the generated entry imported those files.
function byFile(): Node[][] {
  const files = fileList;
  const out: Node[][] = [];
  for (const f of files) {
    const g: Node[] = [];
    for (const c of root.children) { if (c.file === f) { g.push(c); } }
    out.push(g);
  }
  // Anything the stamp never reached, which is a file run on its own.
  const rest: Node[] = [];
  for (const c of root.children) { if (files.indexOf(c.file) < 0) { rest.push(c); } }
  if (rest.length > 0) { out.push(rest); }
  return out;
}

// ------------------------------------------------- the rest of the surface

/// The context of the test that is running.
///
/// Node throws outside one and so does this: there is nothing truthful to
/// answer, every field on a context being about a test.
export function getTestContext(): TestContext {
  const c = running;
  if (c === null) {
    throw new Error("getTestContext() can only be called from inside a test");
  }
  return c;
}

/// A subtest whose failing is the point.
///
/// Node runs `fn` as a child called `<anonymous>` and reports it `✔` with
/// `# EXPECTED FAILURE` where it threw. A body that does not throw fails.
export async function expectFailure(
  t: TestContext,
  fn: () => Promise<void>,
  message?: string,
): Promise<void>;
export async function expectFailure(
  t: TestContext,
  fn: () => void,
  message?: string,
): Promise<void>;
export async function expectFailure(
  t: TestContext,
  fn: () => void | Promise<void>,
  message?: string,
): Promise<void> {
  // `<anonymous>` whatever the message says: node names the subtest that and
  // uses the message nowhere a reporter shows, which one `node -e` settled.
  const _ = message;
  const child = new Node("<anonymous>", TEST, null, t.node);
  child.expected = true;
  child.file = t.node.file;
  child.body = async (): Promise<void> => { await fn(); };
  t.node.children.push(child);
  await t.runner(child);
  if (!child.passed) { t.node.passed = false; }
}

/// `snapshot.setResolveSnapshotPath` and `setDefaultSnapshotSerializers`.
///
/// The first is honoured. The second is not: the serialiser here is
/// `JSON.stringify`, which is what node's default one answers, and a
/// replacement would be a function called per value with the walk that
/// `JSON.stringify` emits at the call already fixed.
export const snapshot = {
  setResolveSnapshotPath: (fn: (file: string) => string): void => { setResolve(fn); },
  setDefaultSnapshotSerializers: (): void => {
    throw new Error(
      "`snapshot.setDefaultSnapshotSerializers` is not built: a snapshot is " +
        "serialised with `JSON.stringify`, whose walk is emitted where the call " +
        "is, so there is no per-value function to replace",
    );
  },
};

/// `test.assert.register`, which adds a member to every test's `assert`.
///
/// Not built, and not a gap that effort closes: `t.assert` is a class whose
/// members are the comparisons the compiler emits from the argument types, and
/// a member added at run time has no call site for one to be emitted at.
export const assert = {
  register: (): void => {
    throw new Error(
      "`test.assert.register` is not built: `t.assert`'s members are " +
        "comparisons emitted from the argument types at each call, and a member " +
        "added at run time has no call to emit one at. Write a plain function",
    );
  },
};

/// Node's programmatic runner, which is not built.
///
/// It takes a list of files and runs them, and a file here has to have been
/// compiled into the binary before the binary started. `ferrits test` is where
/// that list is decided, and it is decided at compile time.
export function run(): never {
  throw new Error(
    "`run()` is not built: it takes files to run and a file has to be compiled " +
      "into this binary before it starts. `ferrits test <paths>` is where that " +
      "list is chosen",
  );
}

// ------------------------------------------------------- the generated half

/// Which file everything registered since the last call came from.
///
/// `ferrits test` writes one wrapper per discovered file, each importing the
/// test file and then calling this. An `import` is hoisted, so a wrapper's own
/// body runs after the file it imported has finished registering, which is
/// exactly when the names of what it registered are known.
export function __file(path: string): void {
  for (let i = stamped; i < registered.length; i++) {
    registered[i]!.file = path;
  }
  stamped = registered.length;
}

/// The file a run that nobody generated an entry for came from, which is the
/// program itself: `ferrits run a.test.ts` is one file and it is this one.
function selfPath(): string {
  const argv = process.argv;
  return argv.length > 0 ? argv[0]! : "";
}
