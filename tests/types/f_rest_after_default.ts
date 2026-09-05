// tsllvm-refuses: a rest parameter cannot follow one with a default
//
// The other half of `f_rest_after_optional.ts`, and the reason the two are not
// one question. A default runs where the argument did not arrive, and what
// says it did not is the count the call appends; a call that packs a rest
// appends none, everything past the fixed parameters being an array already.
function tagged(label = "-", ...args: ReadonlyArray<number>): string {
  return `${label}:${args.join(",")}`;
}

console.log(tagged(), tagged("a", 1));
