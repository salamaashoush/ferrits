// tsc-rejects: TS2322
type Tree = number | Tree[];
const tree: Tree = [1, ["bad"]];
console.log(tree);
