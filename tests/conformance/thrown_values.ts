// bun-diverges: bun's own inspector quotes a string with `"` where node uses
// `'` and breaks a record across lines at a width node keeps on one. The
// values are the same; the shape of the writing is not, and node's is the one
// this compiler is held to.
// What a `catch` binds, which is whatever was thrown and not an `Error`.
//
// A thrown value travels as itself and its counting operations, which is what
// lets any type be thrown at all; what it does not carry is a tag, an
// `unknown` being a word this compiler lays out rather than one the runtime
// knows. So the binding used to be typed `Error` whichever value arrived, and
// `throw "a string"` could not be observed as a string: `typeof e === "string"`
// was a test a program could write and never pass.
//
// The tag is built where the value is caught rather than where it was thrown.
// A throw nobody catches then pays nothing for it, and the runtime raising an
// error of its own needs no boxing at every site that does.

function caught(run: () => void): string {
  try {
    run();
  } catch (e) {
    if (typeof e === "string") {
      return "string:" + e;
    }
    if (typeof e === "number") {
      return "number:" + String(e);
    }
    if (Array.isArray(e)) {
      return "array:" + String(e.length);
    }
    if (e instanceof OutOfRange) {
      return "range:" + e.message;
    }
    if (e instanceof Error) {
      return "error:" + e.name + ":" + e.message;
    }
    return "other";
  }
  return "nothing";
}

class OutOfRange extends Error {}

console.log(caught(() => { throw "a string"; }));
console.log(caught(() => { throw new Error("boom"); }));
console.log(caught(() => { throw new OutOfRange("out"); }));
// An array of `unknown`s rather than of strings: an array that reached the
// `unknown` from a typed value keeps its own elements, so reading them back as
// tagged words is refused. `ROADMAP.md` carries that under the named
// divergences and it is not what this file is about.
console.log(caught(() => { throw ["x", "y", "z"] as unknown[]; }));
console.log(caught(() => { /* nothing */ }));

// The value itself, printed. A string thrown and caught is the same string,
// which is the whole of what was missing.
try {
  throw "plain";
} catch (e) {
  console.log(typeof e, e);
}

// A record goes in under its own tag and comes back out under it. It is a
// `Record` rather than an object literal because a literal is a layout and
// crosses in the described box, which the printer has no arm for: that is the
// same rule an array whose elements are typed keeps.
const detail: Record<string, unknown> = { code: 7, why: "nope" };
try {
  throw detail;
} catch (e) {
  console.log(typeof e, e);
}

// Rethrowing: what was caught as an `unknown` is thrown as one, and the outer
// handler sees what the inner one did.
try {
  try {
    throw "inner";
  } catch (e) {
    throw e;
  }
} catch (e) {
  console.log("rethrown", typeof e, e);
}

// A rejection carries the value the same way, `await` raising it where the
// promise settles rather than where it was made.
async function main(): Promise<void> {
  try {
    await Promise.reject("rejected with a string");
  } catch (e) {
    console.log("rejection", typeof e, e);
  }
  console.log("try     ", await Promise.try((): string => "fine"));
}

void main();
