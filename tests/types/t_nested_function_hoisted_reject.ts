// tsllvm-refuses: `later` is a function declared below this use
//
// JavaScript hoists a function declaration to the top of its block, and this
// compiler binds it where it is written: a closure made at the top of the
// block would capture by value whatever the block had not yet bound. The use
// above the declaration is refused by name rather than answered.
function outer(): number {
  const v = later(2);
  function later(n: number): number { return n * 2; }
  return v;
}
console.log(outer());
