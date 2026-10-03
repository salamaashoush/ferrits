// A `const` bound to a string literal keeps that literal as its type in
// TypeScript, so a call passing the binding where the literal is wanted is
// taken. Here the binding holds a `string` and is read at the literal the
// check stage gives it only where a position wants one, which is what
// TypeScript's freshness amounts to: `let copy = code` below is a `string`,
// and so is a function returning `code`.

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
