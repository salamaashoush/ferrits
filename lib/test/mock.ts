// `mock`, which is not built, and the reason it will not be.
//
// Replacing a function at run time is the one thing this compiler cannot do
// for a program. Every function here is a symbol the linker resolved and every
// call to one is a direct call the optimiser may already have inlined, so
// there is no cell holding the callee to write a different function into. Node
// can do it because a function there is a property of an object and a call is
// a lookup.
//
// What works instead is passing the dependency in, which works under node too
// and is the shape a test can share between the two. The refusal is a throw
// rather than a compile error because this surface is TypeScript rather than a
// table, and a `lib/` file has no `Lower::Refused` to declare one with.

const WHY =
  "`mock` is not built: every function here is a symbol the linker resolved, " +
  "so there is no cell holding the callee to write a replacement into. Pass " +
  "the dependency in instead, which is a test that runs under node too";

/// Node's `MockTracker`, member for member, each of them saying so.
export class MockTracker {
  fn(): never { throw new Error(WHY); }
  method(): never { throw new Error(WHY); }
  getter(): never { throw new Error(WHY); }
  setter(): never { throw new Error(WHY); }
  property(): never { throw new Error(WHY); }
  module(): never { throw new Error(WHY); }
  timers(): never { throw new Error(WHY); }
  reset(): never { throw new Error(WHY); }
  restoreAll(): never { throw new Error(WHY); }
}

export const mock = new MockTracker();
