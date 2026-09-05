// What a test body is handed, and the assertions reached through it.
import { test, describe } from "node:test";

test("the context knows its name", (t) => {
  t.assert.strictEqual(t.name, "the context knows its name");
});

describe("outer", () => {
  test("the context knows its full name", (t) => {
    t.assert.strictEqual(t.fullName, "outer > the context knows its full name");
  });
});

test("diagnostics", (t) => {
  t.diagnostic("a note the reporter prints");
  t.assert.ok(true);
});

test("every assertion", (t) => {
  t.assert.ok(true);
  t.assert.equal(2, 2);
  t.assert.notEqual(1, 2);
  t.assert.strictEqual("x", "x");
  t.assert.notStrictEqual("x", "y");
  t.assert.deepEqual({ a: 1 }, { a: 1 });
  t.assert.notDeepEqual({ a: 1 }, { a: 2 });
  t.assert.deepStrictEqual([[1], [2]], [[1], [2]]);
  t.assert.notDeepStrictEqual([1], [2]);
  t.assert.match("hello", /ell/);
  t.assert.doesNotMatch("hello", /zzz/);
  t.assert.throws(() => { throw new Error("boom"); });
  t.assert.throws(() => { throw new Error("boom"); }, /boom/);
  t.assert.doesNotThrow(() => { const n = 1; console.log("nothing thrown:", n); });
  t.assert.ifError(null);
});

test("a plan that is met", (t) => {
  t.plan(2);
  t.assert.ok(true);
  t.assert.strictEqual(1, 1);
});

test("skipping from inside", (t) => {
  t.skip();
});

test("a failing assertion through the context", (t) => {
  t.assert.deepStrictEqual({ a: 1 }, { a: 2 });
});
