// tsc-rejects: TS2339
// ferrits-refuses: has no property `later`
// A property set from inside another function is not one the declaration
// has: only an assignment in the body the function is declared in adds to
// its type.
function k(): void {}
function setK(): void {
  k.later = 1;
}
setK();
console.log(k);
