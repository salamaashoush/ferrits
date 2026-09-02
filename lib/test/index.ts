// `node:test`, compiled with the tests that import it.
//
// The registration surface, the walk over what it built, and the flags that
// select part of it. A test file is a tree of closures and a run is a walk over
// that tree, which is a data structure and not a syscall: `CLAUDE.md` is where
// that decision is written down and `lib/tui/` is the other surface it made.
//
// **The parallelism is above this file.** `tsllvm test` compiles every
// discovered file into one binary and runs that binary once per shard, so the
// files divide across processes that start in under a millisecond and there is
// no engine to boot in any of them. Inside a shard the order is node's: a
// suite's children run one at a time unless something asks for more, because a
// suite that reordered itself would print differently from node for no reason
// a test author asked for.

export { TestContext, TestAssert } from "./tree.ts";

import {
  Body, Hook, Node, RAN, SKIPPED, SUITE, TEST, TODO, TestContext,
} from "./tree.ts";
import {
  Totals, collectFailures, dotGroup, dotSummary, specFailures, specGroup,
  specSummary, tally, tapGroup, tapSummary,
} from "./report.ts";

// ---------------------------------------------------------- the registry

const root = new Node("", SUITE, null, null);
let current: Node = root;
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

function wrapSync(fn: (t: TestContext) => void): Body {
  return async (t: TestContext): Promise<void> => { fn(t); };
}

function wrapAsync(fn: (t: TestContext) => Promise<void>): Body {
  return async (t: TestContext): Promise<void> => { await fn(t); };
}

function wrapHookSync(fn: () => void): Hook {
  return async (): Promise<void> => { fn(); };
}

function wrapHookAsync(fn: () => Promise<void>): Hook {
  return async (): Promise<void> => { await fn(); };
}

// ------------------------------------------------------------ the surface
//
// Two signatures each, one for a body that answers and one that does not.
// `void | Promise<void>` is one type in TypeScript and two here, and an
// overload set is how a program says both: the body is compiled once per
// signature, which is also what checks that each of them is true.

/// `test(name[, fn])`. A test with no body is a todo, which is node's.
export function test(name: string, fn?: (t: TestContext) => void): void;
export function test(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function test(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  // A test with no body passes: node reports one as `✔` and counts it, which
  // is what `node --test` answers rather than what reading about `todo`
  // suggests.
  const n = new Node(name, TEST, fn === undefined ? null : wrapSync(fn), current);
  place(n);
}

/// node calls this an alias and means it: `it` and `test` are one function.
export function it(name: string, fn?: (t: TestContext) => void): void;
export function it(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function it(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, TEST, fn === undefined ? null : wrapSync(fn), current);
  place(n);
}

/// `describe(name, fn)`. The body runs now and the tests in it run later,
/// which is the order node uses and the reason a `describe` may compute the
/// names it registers.
export function describe(name: string, fn?: () => void): void;
export function describe(name: string, fn?: () => Promise<void>): void;
export function describe(name: string, fn?: () => void | Promise<void>): void {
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
  fn();
  current = outer;
}

/// node's other name for `describe`, and the same body: a cast between the
/// two callback shapes is not one this compiler makes, so the registration is
/// written out rather than forwarded.
export function suite(name: string, fn?: () => void): void;
export function suite(name: string, fn?: () => Promise<void>): void;
export function suite(name: string, fn?: () => void | Promise<void>): void {
  schedule();
  const n = new Node(name, SUITE, null, current);
  place(n);
  if (fn === undefined) { n.mark = TODO; return; }
  const outer = current;
  current = n;
  fn();
  current = outer;
}

/// A test node registers and does not run.
export function skip(name: string, fn?: (t: TestContext) => void): void;
export function skip(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function skip(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, TEST, fn === undefined ? null : wrapSync(fn), current);
  n.mark = SKIPPED;
  place(n);
}

/// A test that runs and does not count against the run, which is node's:
/// `todo` calls the body and reports whatever it did as `# TODO`.
export function todo(name: string, fn?: (t: TestContext) => void): void;
export function todo(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function todo(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, TEST, fn === undefined ? null : wrapSync(fn), current);
  n.mark = TODO;
  place(n);
}

/// Marked to run on its own. Node needs `--test-only` before it means
/// anything, and so does this: without the flag `only` is an ordinary test,
/// which is what node answers and not what its documentation implies.
export function only(name: string, fn?: (t: TestContext) => void): void;
export function only(name: string, fn?: (t: TestContext) => Promise<void>): void;
export function only(name: string, fn?: (t: TestContext) => void | Promise<void>): void {
  schedule();
  const n = new Node(name, TEST, fn === undefined ? null : wrapSync(fn), current);
  n.only = true;
  place(n);
}

export function before(fn: () => void): void;
export function before(fn: () => Promise<void>): void;
export function before(fn: () => void | Promise<void>): void {
  current.before.push(wrapHookSync(fn));
}

export function after(fn: () => void): void;
export function after(fn: () => Promise<void>): void;
export function after(fn: () => void | Promise<void>): void {
  current.after.push(wrapHookSync(fn));
}

export function beforeEach(fn: () => void): void;
export function beforeEach(fn: () => Promise<void>): void;
export function beforeEach(fn: () => void | Promise<void>): void {
  current.beforeEach.push(wrapHookSync(fn));
}

export function afterEach(fn: () => void): void;
export function afterEach(fn: () => Promise<void>): void;
export function afterEach(fn: () => void | Promise<void>): void {
  current.afterEach.push(wrapHookSync(fn));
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
  /// Set by `tsllvm test` when this process is one of several: the summary is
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
function selected(n: Node, o: Options, anyOnly: boolean, files: string[]): boolean {
  // The shard divides the files, so it decides for a suite exactly as it does
  // for a test: a suite belonging to another shard is not run here and not
  // reported here either, or every shard would print an empty copy of it.
  if (o.shards > 1) {
    const i = files.indexOf(n.file);
    // A node whose file is unknown belongs to the first shard rather than to
    // none: dropping it would lose a test silently, which is the one outcome a
    // runner may not have.
    const at = i < 0 ? 0 : i;
    // Contiguous blocks rather than every n-th file, which is what node's own
    // `--test-shard` does. The difference is the order the output comes out
    // in: with blocks, concatenating the shards is the file order a single
    // run would have used, so a sharded report is the unsharded one and a
    // test's own `console.log` lands where node puts it. Round-robin exists
    // to balance a CI matrix across machines, and blocks balance as well for
    // the case this has: files of the same order of size on one machine.
    const lo = Math.floor(((o.shard - 1) * files.length) / o.shards);
    const hi = Math.floor((o.shard * files.length) / o.shards);
    if (at < lo || at >= hi) { return false; }
  }
  if (o.onlyMode && anyOnly && n.kind === TEST && !n.only && !hasOnlyAncestor(n)) {
    return false;
  }
  if (o.pattern !== "" && n.kind === TEST) {
    const re = new RegExp(o.pattern);
    if (!re.test(n.full())) { return false; }
  }
  return true;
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

async function runTest(n: Node, o: Options): Promise<void> {
  const started = performance.now();
  if (n.mark === SKIPPED || n.body === null) {
    n.duration = performance.now() - started;
    return;
  }
  const ctx = new TestContext(n);
  try {
    for (const h of eachHooks(n, true)) { await h(); }
    await n.body(ctx);
    for (const h of eachHooks(n, false)) { await h(); }
    if (n.planned > 0 && n.planned !== n.asserted) {
      n.passed = false;
      n.failureName = "Error";
      n.failure =
        `plan expected ${n.planned} assertions but ${n.asserted} ran`;
    }
  } catch (e) {
    n.passed = false;
    if (e instanceof Error) {
      n.failureName = e.name;
      n.failure = e.message;
    } else {
      n.failureName = "Error";
      n.failure = String(e);
    }
  }
  n.duration = performance.now() - started;
}

async function runSuite(n: Node, o: Options): Promise<void> {
  const started = performance.now();
  const anyOnly = o.onlyMode && anyOnlyIn(root);
  const files = fileOrder();
  const live: Node[] = [];
  for (const c of n.children) {
    if (!selected(c, o, anyOnly, files)) { continue; }
    live.push(c);
  }
  try {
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
  for (const h of n.after) { await h(); }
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

  const began = performance.now();
  const write = (parts: string[]): void => { process.stdout.write(parts.join("")); };
  if (o.reporter === "tap" && !o.child) { write(["TAP version 13\n"]); }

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
    await runSuite(holder, o);
    const lines: string[] = [];
    if (o.reporter === "tap") { plan = tapGroup(holder.children, plan, lines); }
    else if (o.reporter === "dot") { dotGroup(holder.children, lines); }
    else { specGroup(holder.children, lines); }
    write(lines);
    for (const c of holder.children) { done.push(c); }
  }
  root.children = done;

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
      `##tsllvm-counts ${totals.tests} ${totals.suites} ${totals.pass} ` +
        `${totals.fail} ${totals.skipped} ${totals.todo} ${totals.duration} ${plan}\n`,
    );
    if (failed.length > 0) {
      const lines: string[] = [];
      specFailures(failed, lines);
      process.stdout.write("##tsllvm-failures\n");
      process.stdout.write(lines.join(""));
    }
  } else {
    const tail: string[] = [];
    if (o.reporter === "tap") { tapSummary(totals, plan, tail); }
    else if (o.reporter === "dot") { dotSummary(totals, tail); }
    else { specSummary(totals, tail); }
    if (o.reporter === "spec" && failed.length > 0) {
      tail.push("\n");
      tail.push("✖ failing tests:\n");
      specFailures(failed, tail);
    }
    write(tail);
  }
  if (totals.fail > 0) { process.exitCode = 1; }
}

/// The registered nodes grouped by the file that registered them, in the
/// order the generated entry imported those files.
function byFile(): Node[][] {
  const files = fileOrder();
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

// ------------------------------------------------------- the generated half

/// Which file everything registered since the last call came from.
///
/// `tsllvm test` writes one wrapper per discovered file, each importing the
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
/// program itself: `tsllvm run a.test.ts` is one file and it is this one.
function selfPath(): string {
  const argv = process.argv;
  return argv.length > 0 ? argv[0]! : "";
}
