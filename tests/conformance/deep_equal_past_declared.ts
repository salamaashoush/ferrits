// Deep equality counts the properties a value read out of a document holds
// past the ones its type declares. They are own properties like the rest, so
// two documents differing only there differ, and one that has them is not
// equal to a literal that could not have been written with them.

import assert from "node:assert";

interface Pkg {
  name: string;
  version?: string;
}

function attempt(label: string, body: () => void): void {
  try {
    body();
    console.log(label, "equal");
  } catch (e) {
    console.log(label, e instanceof Error && e.name === "AssertionError" ? "differs" : "threw");
  }
}

const a = JSON.parse('{"name":"a","version":"1","extra":{"k":[1,2]}}') as Pkg;
const b = JSON.parse('{"name":"a","version":"1","extra":{"k":[1,2]}}') as Pkg;
const c = JSON.parse('{"name":"a","version":"1","extra":{"k":[1,3]}}') as Pkg;
const d = JSON.parse('{"name":"a","version":"1"}') as Pkg;
const lit: Pkg = { name: "a", version: "1" };

attempt("same document", () => assert.deepStrictEqual(a, b));
attempt("undeclared differs", () => assert.deepStrictEqual(a, c));
attempt("undeclared missing", () => assert.deepStrictEqual(a, d));
attempt("missing against undeclared", () => assert.deepStrictEqual(d, a));
attempt("document against literal", () => assert.deepStrictEqual(d, lit));
attempt("literal against document", () => assert.deepStrictEqual(lit, d));
attempt("undeclared against literal", () => assert.deepStrictEqual(a, lit));
attempt("loose same", () => assert.deepEqual(a, b));
attempt("loose differs", () => assert.deepEqual(a, c));
attempt("not deep", () => assert.notDeepStrictEqual(a, c));
attempt("not deep same", () => assert.notDeepStrictEqual(a, b));
attempt("partial holds", () => assert.partialDeepStrictEqual(a, d));
attempt("partial lacks", () => assert.partialDeepStrictEqual(d, a));
