// tsc-rejects: TS2339
// ferrits-refuses: has no property `tag`
// A `let` can be given another function, so an assignment beside it says
// nothing about the one it holds: only a `const` and a `function` take
// members this way.
let l = (): number => 1;
l.tag = "t";
console.log(l.tag);
