// The tree a test file registers, and the context a body is handed.
//
// A suite is a node with children and a test is a node with a body, so one
// walk runs both and the hooks belong to whichever node declared them. That is
// the whole data structure, and it is why this surface is TypeScript rather
// than a line of `src/api/` per method: a tree of closures compiled with the
// program that wrote them is monomorphic classes over reference counting, with
// no call boundary in the middle of an assertion.

import assert from "node:assert";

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
  /// Filled in by the run.
  passed: boolean;
  duration: number;
  failure: string;
  failureName: string;
  diagnostics: string[];
  /// How many assertions the body said it would make, and how many it did.
  planned: number;
  asserted: number;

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
    this.passed = true;
    this.duration = 0;
    this.failure = "";
    this.failureName = "";
    this.diagnostics = [];
    this.planned = 0;
    this.asserted = 0;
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
}

/// What a test body is called with.
export class TestContext {
  node: Node;
  assert: TestAssert;

  constructor(node: Node) {
    this.node = node;
    this.assert = new TestAssert(node);
  }

  get name(): string {
    return this.node.name;
  }

  get fullName(): string {
    return this.node.full();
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
