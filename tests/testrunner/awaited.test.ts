// A test that fails after its first `await`.
//
// This is the fixture that catches the mistake every other one here missed. A
// registration that calls the body without awaiting it drops the promise, and
// a test whose assertions all run before its first `await` still passes: every
// other file in this directory agreed with node while an assertion after an
// `await` was invisible and the run exited zero.
import { before, beforeEach, describe, test } from "node:test";
import assert from "node:assert";

test("a failure after an await is seen", async () => {
  await Promise.resolve(1);
  assert.strictEqual("got", "want");
});

test("a throw after an await is seen", async () => {
  await Promise.resolve(1);
  throw new Error("thrown after the await");
});

test("a passing async test still finishes its body", async (t) => {
  const seen: string[] = [];
  seen.push("before");
  await Promise.resolve(1);
  seen.push("after");
  t.assert.deepStrictEqual(seen, ["before", "after"]);
});

describe("hooks are awaited too", () => {
  const order: string[] = [];
  before(async () => { await Promise.resolve(1); order.push("before"); });
  beforeEach(async () => { await Promise.resolve(1); order.push("each"); });
  test("sees what the hooks did", (t) => {
    t.assert.deepStrictEqual(order, ["before", "each"]);
  });
});
