export class Tree {
  readonly name: string;
  readonly kids: Tree[];
  parent: Tree | undefined = undefined;
  constructor(name: string, kids: Tree[]) {
    this.name = name;
    this.kids = kids;
    for (const k of kids) k.parent = this;
  }
}

export function build(depth: number): Tree {
  const kids: Tree[] = [];
  if (depth > 0) for (let i = 0; i < 3; i++) kids.push(build(depth - 1));
  return new Tree(`d${depth}`, kids);
}

export function count(t: Tree): number {
  let n = 1;
  for (const k of t.kids) n += count(k);
  return n;
}
