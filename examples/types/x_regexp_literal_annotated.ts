// `RegExp` names the object `new RegExp` builds, because that is the one of
// the two that is a value: a pattern written down compiles to the matcher
// emitted for it and there is nothing to put in a slot.
//
// Where the position wants the value, the object over that same matcher is
// what the literal answers, which is what `new RegExp(/a+/)` already built.
// The pattern is compiled either way; a wrapper taking a `RegExp` would
// otherwise only ever be callable with `new RegExp("...")`.
const r: RegExp = /a+/;
console.log(r.test("aaa"), r.test("b"), r.source, r.flags);

function matches(text: string, pattern: RegExp): boolean {
  return pattern.test(text);
}
console.log(matches("hello", /ell/), matches("hello", /zz/));
