import { strictEqual } from "node:assert";

let order = "";
class Resource {
  private label: string;
  private fail: boolean;
  constructor(label: string, fail: boolean) {
    this.label = label;
    this.fail = fail;
  }
  [Symbol.dispose](): void {
    order += this.label;
    if (this.fail) throw undefined;
  }
}

let caught = false;
try {
  using resource = new Resource("a", false);
  throw undefined;
} catch (error) {
  caught = true;
  strictEqual(error, undefined);
}
strictEqual(caught, true);
strictEqual(order, "a");

caught = false;
try {
  using resource = new Resource("b", true);
} catch (error) {
  caught = true;
  strictEqual(error, undefined);
}
strictEqual(caught, true);
strictEqual(order, "ab");

caught = false;
try {
  using outer = new Resource("c", false);
  using inner = new Resource("d", true);
  throw undefined;
} catch (error) {
  caught = true;
  strictEqual((error as Error).name, "SuppressedError");
}
strictEqual(caught, true);
strictEqual(order, "abdc");

caught = false;
try {
  using absent = undefined;
  using empty = null;
  throw undefined;
} catch (error) {
  caught = true;
  strictEqual(error, undefined);
}
strictEqual(caught, true);

function returning(): number {
  using resource = new Resource("e", true);
  return 1;
}
caught = false;
try {
  returning();
} catch (error) {
  caught = true;
  strictEqual(error, undefined);
}
strictEqual(caught, true);
strictEqual(order, "abdce");

for (const exit of ["break", "continue"]) {
  caught = false;
  try {
    for (let i = 0; i < 2; i++) {
      using resource = new Resource(exit, true);
      if (exit === "break") break;
      continue;
    }
  } catch (error) {
    caught = true;
    strictEqual(error, undefined);
  }
  strictEqual(caught, true);
}
strictEqual(order, "abdcebreakcontinue");

function caughtInside(): number {
  using outer = new Resource("outer", false);
  try {
    using inner = new Resource("inner", true);
    return 7;
  } catch (error) {
    strictEqual(error, undefined);
    order += "caught";
  }
  return 8;
}
strictEqual(caughtInside(), 8);
strictEqual(order, "abdcebreakcontinueinnercaughtouter");

console.log("undefined disposal completions passed");
