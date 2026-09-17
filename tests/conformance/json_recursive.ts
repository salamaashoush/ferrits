function src(s: string): string { return s.trim(); }
interface Tree { name: string; kids: Tree[]; parent?: Tree | null }
const t = JSON.parse(src('{"name":"root","kids":[{"name":"a","kids":[{"name":"a1","kids":[]}]},{"name":"b","kids":[],"parent":null}]}')) as Tree;
const walk = (n: Tree, depth: number): string => "  ".repeat(depth) + n.name + "\n" + n.kids.map((k) => walk(k, depth + 1)).join("");
console.log(walk(t, 0), JSON.stringify(t));
let deep = "";
for (let i = 0; i < 1500; i++) deep += '{"name":"d","kids":[';
deep += '{"name":"leaf","kids":[]}';
for (let i = 0; i < 1500; i++) deep += "]}";
let n = JSON.parse(src(deep)) as Tree;
let levels = 0;
while (n.kids.length > 0) { n = n.kids[0]!; levels++; }
console.log(levels, n.name);
