// `t.assert.snapshot`, against the file beside this one.
//
// The file is checked in and node wrote it, so this compares what this
// compiler serialises against what node serialised for the same values rather
// than against itself.
import { test } from "node:test";

test("an object", (t) => {
  t.assert.snapshot({ name: "acme", ports: [80, 443], nested: { on: true } });
});

test("a string", (t) => {
  t.assert.snapshot("a plain string");
});

test("a number and then another", (t) => {
  t.assert.snapshot(42);
  t.assert.snapshot([1, 2, 3]);
});
