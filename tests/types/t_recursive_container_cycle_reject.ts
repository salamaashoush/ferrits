// tsc-rejects: TS2456
type Tree = number | Tree | Tree[];
const tree: Tree = 1;
console.log(tree);
