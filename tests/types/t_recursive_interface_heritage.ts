interface Wrap<T> { value: T; }
interface Tree<T> extends Wrap<Tree<T>[]> { label: T; }
function read(tree: Tree<number>): number { return tree.label; }
console.log("recursive heritage");
