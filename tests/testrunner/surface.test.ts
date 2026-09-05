// The rest of what a test body is handed, and the exports around it.
import { test, describe, getTestContext, expectFailure } from "node:test";
import assert from "node:assert";

test("the context describes itself", (t) => {
  const file = t.filePath.split("/");
  t.assert.strictEqual(file[file.length - 1], "surface.test.ts");
  t.assert.strictEqual(t.passed, false);
  // `ok` rather than `strictEqual`: a failed comparison inspects both sides,
  // and this compiler declines to print an `Error` at all because node prints
  // one as its stack and there are no frames here to write.
  t.assert.ok(t.error === null);
  t.assert.strictEqual(t.tags.length, 0);
  // Node answers the worker index under `--test` and nothing when the file is
  // run on its own; here it is the shard, and a file run on its own has none.
  const worker = t.workerId;
  t.assert.ok(worker === undefined || worker >= 1);
  t.assert.strictEqual(t.attempt, 0);
  t.assert.ok(t.signal.aborted === false);
  t.assert.strictEqual(getTestContext().name, "the context describes itself");
});

test("logs print above and diagnostics below", (t) => {
  t.log("a log line");
  t.diagnostic("a diagnostic line");
  t.assert.ok(true);
});

test("subtests", async (t) => {
  t.beforeEach(() => { console.log("subtest each"); });
  await t.test("the first", (s) => { s.assert.strictEqual(1, 1); });
  await t.test("the second", async (s) => { s.assert.ok(true); });
});

test("a subtest that fails takes its parent with it", async (t) => {
  await t.test("this one fails", () => { assert.strictEqual("a", "b"); });
});

test("a failure that was expected", async (t) => {
  await expectFailure(t, () => { throw new Error("as intended"); });
});

test("waitFor polls until it stops throwing", async (t) => {
  let n = 0;
  const got = await t.waitFor((): number => {
    n = n + 1;
    if (n < 3) { throw new Error("not yet"); }
    return n;
  });
  t.assert.strictEqual(got, 3);
});

describe("hooks on the context", () => {
  test("run around each subtest", async (t) => {
    const order: string[] = [];
    t.beforeEach(() => { order.push("before"); });
    t.afterEach(() => { order.push("after"); });
    await t.test("one", () => { order.push("one"); });
    await t.test("two", () => { order.push("two"); });
    t.assert.deepStrictEqual(order, ["before", "one", "after", "before", "two", "after"]);
  });
});
