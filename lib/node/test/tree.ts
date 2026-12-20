// The tree a test file registers, and the context a body is handed.
//
// A suite is a node with children and a test is a node with a body, so one
// walk runs both and the hooks belong to whichever node declared them. That is
// the whole data structure, and it is why this surface is TypeScript rather
// than a line of `crates/ferrits/src/api/` per method: a tree of closures compiled with the
// program that wrote them is monomorphic classes over reference counting, with
// no call boundary in the middle of an assertion.

import assert from "node:assert";
import { compare, compareFile } from "./snapshot.ts";
import { MockTracker, mock } from "./mock.ts";

/// What a test or a suite body is once it has been registered. Both shapes a
/// program may write are wrapped into this one, so the walk has a single type
/// to hold and to await.
export type Body = (t: TestContext) => Promise<void>;

/// A `before`, `after`, `beforeEach` or `afterEach`, which take no context.
export type Hook = () => Promise<void>;

export const TEST = 0;
export const SUITE = 1;

/// Why a test did not run, or did not count.
export const RAN = 0;
export const SKIPPED = 1;
export const TODO = 2;
/// Ran and was given up on, which is what a timeout leaves behind. Node counts
/// these apart from failures and still exits non-zero for them.
export const CANCELLED = 3;

/// One node of the tree: a test where `body` is set, a suite otherwise.
export class Node {
  name: string;
  kind: number;
  body: Body | null;
  parent: Node | null;
  children: Node[];
  /// Set by `skip`, `todo` and `only`, or by the context while running.
  mark: number;
  reason: string;
  only: boolean;
  /// How many children may be in flight at once. Zero is inherited from the
  /// enclosing suite, and one is node's default: a file's tests run in the
  /// order they were written unless something says otherwise.
  concurrency: number;
  /// Milliseconds, or zero for none. Node's `--test-timeout` sets this for
  /// every test that does not carry its own.
  timeout: number;
  before: Hook[];
  after: Hook[];
  beforeEach: Hook[];
  afterEach: Hook[];
  /// Which file registered this node, stamped after that file is evaluated.
  /// Node prints it in front of every failure, and it is what a shard is
  /// divided on.
  file: string;
  /// `t.log` lines, which node prints above the test's own result where
  /// `t.diagnostic` prints below it. Both read `ℹ`; the position is the
  /// difference and it is node's.
  logs: string[];
  /// `t.tags`, which is always empty until the options bag is built: node
  /// fills it from `{ tags: [...] }` and there is no other way to set one.
  tags: string[];
  /// The error a failing body threw, which `t.error` answers. The message is
  /// kept separately because a failure the runner itself reports, a plan that
  /// was not met, has a message and no error.
  err: Error | null;
  /// Whether the run has left this node, which is what `t.passed` waits for:
  /// node answers `false` from inside a body that has not finished.
  finished: boolean;
  /// Made by `expectFailure`, so a body that throws is what makes it pass.
  expected: boolean;
  /// Set by `t.runOnly`, which turns `only` on for this node's children
  /// without `--test-only` being on for the run.
  runOnlyHere: boolean;
  /// Whether this node's `before` hooks have run. A suite runs them when the
  /// walk enters it; a test that makes subtests runs them before the first
  /// one, which is the only point at which it is known there will be any.
  beforeRan: boolean;
  /// Filled in by the run.
  passed: boolean;
  duration: number;
  failure: string;
  failureName: string;
  diagnostics: string[];
  /// How many assertions the body said it would make, and how many it did.
  planned: number;
  asserted: number;
  /// How many snapshots this test has taken, which is what numbers the key.
  snapshots: number;

  constructor(name: string, kind: number, body: Body | null, parent: Node | null) {
    this.name = name;
    this.kind = kind;
    this.body = body;
    this.parent = parent;
    this.children = [];
    this.mark = RAN;
    this.reason = "";
    this.only = false;
    this.concurrency = 0;
    this.timeout = 0;
    this.before = [];
    this.after = [];
    this.beforeEach = [];
    this.afterEach = [];
    this.file = "";
    this.logs = [];
    this.tags = [];
    this.err = null;
    this.finished = false;
    this.expected = false;
    this.runOnlyHere = false;
    this.beforeRan = false;
    this.passed = true;
    this.duration = 0;
    this.failure = "";
    this.failureName = "";
    this.diagnostics = [];
    this.planned = 0;
    this.asserted = 0;
    this.snapshots = 0;
  }

  /// The name with every enclosing suite in front of it, which is what
  /// `--test-name-pattern` matches against and what `t.fullName` answers.
  full(): string {
    const parts: string[] = [];
    let at: Node | null = this;
    while (at !== null && at.parent !== null) {
      parts.push(at.name);
      at = at.parent;
    }
    let out = "";
    for (let i = parts.length - 1; i >= 0; i--) {
      out = out === "" ? parts[i]! : out + " > " + parts[i]!;
    }
    return out;
  }

  /// Whether the reporter draws this as a branch. A test with subtests is one
  /// and is still counted as a test, which is what node answers: `t.test`
  /// inside a body makes children without making a suite.
  branch(): boolean {
    return this.children.length > 0;
  }

  /// How deep this node sits, which is the reporter's indent.
  depth(): number {
    let n = 0;
    let at: Node | null = this.parent;
    while (at !== null && at.parent !== null) {
      n++;
      at = at.parent;
    }
    return n;
  }
}

/// The assertions reached through a test's context.
///
/// Every one of these is `node:assert`'s, which is a comparison the compiler
/// emits at the call from the two argument types. Going through this class
/// costs the call and nothing else: the wrapper is one line and the walk
/// inside it is the same walk `assert.deepStrictEqual` would have emitted.
///
/// `T` rather than `unknown`, because the comparison is written from the types
/// and `unknown` would throw them away: `deepStrictEqual` over two `unknown`s
/// is a runtime walk where over two shapes it is the fields in order.
export class TestAssert {
  owner: Node;

  constructor(owner: Node) {
    this.owner = owner;
  }

  /// Counted so `t.plan(n)` has something to check.
  private counted(): void {
    this.owner.asserted = this.owner.asserted + 1;
  }

  ok(value: boolean, message?: string): void {
    this.counted();
    if (message === undefined) { assert.ok(value); } else { assert.ok(value, message); }
  }

  equal<T>(actual: T, expected: T, message?: string): void {
    this.counted();
    if (message === undefined) { assert.equal(actual, expected); }
    else { assert.equal(actual, expected, message); }
  }

  notEqual<T>(actual: T, expected: T, message?: string): void {
    this.counted();
    if (message === undefined) { assert.notEqual(actual, expected); }
    else { assert.notEqual(actual, expected, message); }
  }

  strictEqual<T>(actual: T, expected: T, message?: string): void {
    this.counted();
    if (message === undefined) { assert.strictEqual(actual, expected); }
    else { assert.strictEqual(actual, expected, message); }
  }

  notStrictEqual<T>(actual: T, expected: T, message?: string): void {
    this.counted();
    if (message === undefined) { assert.notStrictEqual(actual, expected); }
    else { assert.notStrictEqual(actual, expected, message); }
  }

  deepEqual<T>(actual: T, expected: T, message?: string): void {
    this.counted();
    if (message === undefined) { assert.deepEqual(actual, expected); }
    else { assert.deepEqual(actual, expected, message); }
  }

  notDeepEqual<T>(actual: T, expected: T, message?: string): void {
    this.counted();
    if (message === undefined) { assert.notDeepEqual(actual, expected); }
    else { assert.notDeepEqual(actual, expected, message); }
  }

  deepStrictEqual<T>(actual: T, expected: T, message?: string): void {
    this.counted();
    if (message === undefined) { assert.deepStrictEqual(actual, expected); }
    else { assert.deepStrictEqual(actual, expected, message); }
  }

  notDeepStrictEqual<T>(actual: T, expected: T, message?: string): void {
    this.counted();
    if (message === undefined) { assert.notDeepStrictEqual(actual, expected); }
    else { assert.notDeepStrictEqual(actual, expected, message); }
  }

  partialDeepStrictEqual<T, U>(actual: T, expected: U, message?: string): void {
    this.counted();
    if (message === undefined) { assert.partialDeepStrictEqual(actual, expected); }
    else { assert.partialDeepStrictEqual(actual, expected, message); }
  }

  match(text: string, pattern: RegExp, message?: string): void {
    this.counted();
    if (message === undefined) { assert.match(text, pattern); }
    else { assert.match(text, pattern, message); }
  }

  doesNotMatch(text: string, pattern: RegExp, message?: string): void {
    this.counted();
    if (message === undefined) { assert.doesNotMatch(text, pattern); }
    else { assert.doesNotMatch(text, pattern, message); }
  }

  throws(fn: () => void, pattern?: RegExp): void {
    this.counted();
    if (pattern === undefined) { assert.throws(fn); } else { assert.throws(fn, pattern); }
  }

  doesNotThrow(fn: () => void): void {
    this.counted();
    assert.doesNotThrow(fn);
  }

  async rejects(promise: Promise<void>, pattern?: RegExp): Promise<void> {
    this.counted();
    if (pattern === undefined) { await assert.rejects(promise); }
    else { await assert.rejects(promise, pattern); }
  }

  async doesNotReject(promise: Promise<void>): Promise<void> {
    this.counted();
    await assert.doesNotReject(promise);
  }

  fail(message?: string): void {
    this.counted();
    if (message === undefined) { assert.fail(); } else { assert.fail(message); }
  }

  ifError(value: string | null): void {
    this.counted();
    assert.ifError(value);
  }

  /// `t.assert.snapshot(value)`, against the file node keeps beside this one.
  ///
  /// The key is the test's name and how many snapshots it has taken, which is
  /// node's: two calls in one body are `name 1` and `name 2`.
  snapshot<T>(value: T): void {
    this.counted();
    this.owner.snapshots = this.owner.snapshots + 1;
    const key = `${this.owner.name} ${this.owner.snapshots}`;
    const serialised = JSON.stringify(value, null, 2);
    const found = compare(this.owner.file, key, serialised);
    if (found.missing !== "") { assert.fail(found.missing); }
    // Between newlines, which is how the entry sits in the file and so what
    // node compares: its `actual` reads `'\n{\n  "a": 1\n}\n'`. The message
    // is then `strictEqual`'s over two strings, emitted at this call.
    assert.strictEqual("\n" + serialised + "\n", "\n" + found.had + "\n");
  }

  /// The same against a file the call names.
  fileSnapshot<T>(value: T, path: string): void {
    this.counted();
    const serialised = JSON.stringify(value, null, 2);
    const found = compareFile(path, serialised);
    if (found.missing !== "") { assert.fail(found.missing); }
    assert.strictEqual(serialised, found.had);
  }
}

/// What a test body is called with.
///
/// `runner` is how a subtest runs: the walk lives in `index.ts` and this file
/// cannot import it, an import cycle having no evaluation order that runs each
/// module once. So the walk hands itself over when it builds the context,
/// which is one field rather than a second copy of the runner.
export class TestContext {
  node: Node;
  assert: TestAssert;
  runner: (n: Node) => Promise<void>;
  /// The same tracker the module exports, which refuses by name.
  mock: MockTracker;
  /// Aborted by nothing, and truthfully so: node aborts a test's signal on a
  /// timeout or a cancellation, and neither is built here.
  signal: AbortSignal;

  constructor(node: Node, runner: (n: Node) => Promise<void>) {
    this.node = node;
    this.assert = new TestAssert(node);
    this.runner = runner;
    this.mock = mock;
    this.signal = new AbortController().signal;
  }

  get name(): string {
    return this.node.name;
  }

  get fullName(): string {
    return this.node.full();
  }

  /// The file that registered this test.
  get filePath(): string {
    return this.node.file;
  }

  /// Whether this test has passed, which is `false` from inside a body that
  /// has not finished. Node answers the same, and a body reading it about
  /// itself is asking about its subtests.
  get passed(): boolean {
    return this.node.finished && this.node.passed;
  }

  /// What a failing body threw, or nothing while it is still running.
  get error(): Error | null {
    return this.node.err;
  }

  get tags(): string[] {
    return this.node.tags;
  }

  /// Node answers the worker index under `--test` and nothing where the file
  /// was run on its own. The parallelism here is processes rather than
  /// workers, so what stands in for the index is the shard, and a run that
  /// was given no shard has none of either.
  get workerId(): number | undefined {
    return worker;
  }

  /// Which retry this is. Nothing here retries, so it is always the first.
  get attempt(): number {
    return 0;
  }

  /// A line the reporter prints above this test's own result, where
  /// `diagnostic` prints below it. Both read `ℹ`, and the position is the
  /// whole difference; it is node's and it was read off `node --test`.
  log(message: string): void {
    this.node.logs.push(message);
  }

  /// Run only the children marked `only`, for this node, without
  /// `--test-only` being on for the whole run.
  runOnly(on: boolean): void {
    this.node.runOnlyHere = on;
  }

  /// A subtest, run where it is written. Node awaits one and so does a body
  /// that writes it; the parent then reports as a branch and still counts as
  /// one test.
  async test(name: string, fn?: (t: TestContext) => Promise<void>): Promise<void>;
  async test(name: string, fn?: (t: TestContext) => void): Promise<void>;
  async test(name: string, fn?: (t: TestContext) => void | Promise<void>): Promise<void> {
    const child = new Node(name, TEST, null, this.node);
    if (fn !== undefined) {
      const f = fn;
      child.body = async (t: TestContext): Promise<void> => { await f(t); };
    }
    child.file = this.node.file;
    this.node.children.push(child);
    // `t.before` runs once, in front of the first subtest: that is the first
    // moment it is known there is going to be one.
    if (!this.node.beforeRan) {
      this.node.beforeRan = true;
      for (const h of this.node.before) { await h(); }
    }
    await this.runner(child);
    if (!child.passed) { this.node.passed = false; }
  }

  /// The four hooks, for this node's subtests.
  before(fn: () => Promise<void>): void;
  before(fn: () => void): void;
  before(fn: () => void | Promise<void>): void {
    this.node.before.push(async (): Promise<void> => { await fn(); });
  }

  after(fn: () => Promise<void>): void;
  after(fn: () => void): void;
  after(fn: () => void | Promise<void>): void {
    this.node.after.push(async (): Promise<void> => { await fn(); });
  }

  beforeEach(fn: () => Promise<void>): void;
  beforeEach(fn: () => void): void;
  beforeEach(fn: () => void | Promise<void>): void {
    this.node.beforeEach.push(async (): Promise<void> => { await fn(); });
  }

  afterEach(fn: () => Promise<void>): void;
  afterEach(fn: () => void): void;
  afterEach(fn: () => void | Promise<void>): void {
    this.node.afterEach.push(async (): Promise<void> => { await fn(); });
  }

  /// Calls `fn` until it stops throwing, or gives up. Node polls every 50 ms
  /// for a second by default and answers what the call finally returned.
  async waitFor<T>(fn: () => T): Promise<T> {
    const interval = 50;
    const timeout = 1000;
    const began = performance.now();
    for (;;) {
      try {
        return fn();
      } catch (e) {
        if (performance.now() - began >= timeout) { throw e; }
      }
      await sleep(interval);
    }
  }

  /// A line the reporter prints under this test.
  diagnostic(message: string): void {
    this.node.diagnostics.push(message);
  }

  /// Marks the running test skipped. The body carries on: node reports the
  /// test as skipped whatever the rest of it does, and stopping here would be
  /// a `return` the program did not write.
  skip(message?: string): void {
    this.node.mark = SKIPPED;
    this.node.reason = message ?? "";
  }

  todo(message?: string): void {
    this.node.mark = TODO;
    this.node.reason = message ?? "";
  }

  /// How many assertions this test intends to make, checked when it ends.
  plan(count: number): void {
    this.node.planned = count;
  }
}

/// Which shard this process is, set by the walk once it has read the flags.
let worker: number | undefined = undefined;

export function setWorker(n: number): void {
  worker = n;
}

/// What a `describe` body is handed.
///
/// Node's is a smaller thing than a test's: it has the names, the file, the
/// signal, and the two ways of saying something, and none of the assertions.
/// A suite asserts nothing, so there is nothing for one to reach.
export class SuiteContext {
  node: Node;
  signal: AbortSignal;

  constructor(node: Node) {
    this.node = node;
    this.signal = new AbortController().signal;
  }

  get name(): string {
    return this.node.name;
  }

  get fullName(): string {
    return this.node.full();
  }

  get filePath(): string {
    return this.node.file;
  }

  get passed(): boolean {
    return this.node.finished && this.node.passed;
  }

  get attempt(): number {
    return 0;
  }

  log(message: string): void {
    this.node.logs.push(message);
  }

  diagnostic(message: string): void {
    this.node.diagnostics.push(message);
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise<void>((resolve): void => {
    setTimeout((): void => { resolve(); }, ms);
  });
}
