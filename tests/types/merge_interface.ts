// Two interfaces of the same name are one type with the members of both, which
// is the only one of TypeScript's four declaration-merging forms this compiler
// has. `NEXT-EXTEND.md` has the other three and what each of node, bun and
// `tsc` does with them.
interface Box {
  height: number;
}
interface Box {
  width: number;
}

const b: Box = { height: 5, width: 6 };
console.log(b.height + b.width);
