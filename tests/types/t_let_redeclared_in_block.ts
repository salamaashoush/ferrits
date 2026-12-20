// tsc-rejects: TS2451
// ferrits-refuses: Identifier `refused` has already been declared
// A `let` declared twice in one function body. The binder reports it, and
// the report used to be dropped: the second declaration then shared the
// first one's local, typed as a number by one and assigned a string by the
// other, and the module failed to assemble.
function run(): string {
  let refused = 0;
  refused++;
  let refused = "twice";
  return refused;
}
console.log(run());
export {};
