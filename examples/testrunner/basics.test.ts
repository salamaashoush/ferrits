// The registration surface, run against node by `testrunner.sh`.
import { test, it, describe, suite, before, after, beforeEach, afterEach, skip, todo } from "node:test";
import assert from "node:assert";

test("a plain test", () => {
  assert.strictEqual(1 + 1, 2);
});

test("an async test", async () => {
  const v = await Promise.resolve(7);
  assert.strictEqual(v, 7);
});

it("it is test under another name", () => {
  assert.ok(true);
});

test("a failing test", () => {
  assert.strictEqual("got", "want");
});

test("a test that throws", () => {
  throw new Error("thrown from the body");
});

describe("a suite", () => {
  before(() => { console.log("suite before"); });
  after(() => { console.log("suite after"); });
  beforeEach(() => { console.log("each before"); });
  afterEach(() => { console.log("each after"); });

  it("runs its children in order", () => {
    assert.deepStrictEqual([1, 2, 3], [1, 2, 3]);
  });

  it("and the second one too", async () => {
    assert.notStrictEqual({ a: 1 }, { a: 1 });
  });

  describe("nested", () => {
    it("goes one deeper", () => {
      assert.deepStrictEqual({ x: { y: [1] } }, { x: { y: [1] } });
    });
  });
});

suite("suite is describe under another name", () => {
  it("holds a test", () => { assert.ok(1 > 0); });
});

skip("a skipped test", () => {
  throw new Error("this body must not run");
});

todo("a todo test", () => {
  console.log("todo bodies do run");
});

test("a test with no body");
