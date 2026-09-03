// tsllvm-refuses: expected `"en" | "fr"`, found `string`
//
// A `const` bound to a string literal keeps that literal as its type in
// TypeScript and widens to `string` here, so a call passing the binding is
// refused where `tsc` takes it. `tsc --strict` reports nothing about this
// file, which is what makes it a gap rather than a difference of opinion.
//
// The fix is not the obvious one. Keeping the literal would change the type of
// every `const` in every program, and TypeScript only gets away with that
// because a literal type there is *fresh*: it widens again the moment it
// reaches a mutable binding or a return position. Without that notion,
// `let copy = code` below would be `"fr"` and the line after it would fail,
// and a function returning `code` would answer `"fr"` where tsc answers
// `string`. So this waits on freshness rather than on the narrowing.
//
// `NEXT-ICU.md` is where it matters and why it is not blocking there: reading
// a locale out of a binding is a question about the call site, which
// `written_name` already asks, rather than a question about the type.

function pick(locale: "en" | "fr"): string {
  return locale;
}

const code = "fr";
console.log(pick(code));

// The half that has to keep working, and the reason freshness comes first: a
// name that can be reassigned is not one string.
let copy = code;
copy = "en";
console.log(copy);

export {};
