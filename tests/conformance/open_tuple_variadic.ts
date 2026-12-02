// Conformance test for variadic heterogeneous tuples `[T0, ...U[]]` and
// `instanceof Number` / `instanceof Boolean`.

type Command = [string, ...number[]];
type TaggedPair = [string, boolean, ...number[]];

function evalCmd(cmd: Command): string {
  const op: string = cmd[0];
  const x: number = cmd[1] ?? 0;
  const y: number = cmd[2] ?? 0;
  const [head, ...nums] = cmd;
  let sum = 0;
  for (let i = 0; i < nums.length; i++) {
    sum += nums[i] ?? 0;
  }
  return `${op}:${head}:${x},${y}:sum=${sum}:len=${cmd.length}`;
}

const c1: Command = ["M", 10, 20];
const c2: Command = ["H", 42];
const c3: Command = ["Z"];
const extra = [1, 2, 3];
const c4: Command = ["C", ...extra];

console.log(evalCmd(c1));
console.log(evalCmd(c2));
console.log(evalCmd(c3));
console.log(evalCmd(c4));

const tp: TaggedPair = ["ok", true, 5, 6, 7];
const [label, flag, ...rest] = tp;
console.log("tp:", label, flag, rest.join(","));

// Writable open tuple
c1[0] = "L";
c1[1] = 99;
console.log("mut:", c1[0], c1[1], c1[2]);

// Dynamic index reads joined union
const dynIdx = 1;
console.log("dyn:", c1[dynIdx]);

// `instanceof Number` / `instanceof Boolean`
const n: number | string = 42;
const b: boolean | number = true;
console.log("inst:", n instanceof Number, b instanceof Boolean);

// 3-arg Array.prototype.fill with positive, negative, and undefined bounds
const f1 = [1, 2, 3, 4, 5].fill(9, 1, 4);
const f2 = [1, 2, 3, 4, 5].fill(7, -3, -1);
const f3 = [1, 2, 3, 4, 5].fill(0, undefined, 2);
const f4 = [1, 2, 3, 4, 5].fill(8, 3, undefined);
console.log("fill:", f1.join(","), f2.join(","), f3.join(","), f4.join(","));

// Circular struct literal initialized with null placeholders through unknown
interface RingNode {
  val: number;
  prev: RingNode;
  next: RingNode;
}
function makeNode(val: number): RingNode {
  return ({ val, prev: null, next: null } as unknown) as RingNode;
}
const r1 = makeNode(10);
const r2 = makeNode(20);
r1.next = r2;
r1.prev = r2;
r2.next = r1;
r2.prev = r1;
console.log("ring:", r1.val, r1.next.val, r1.next.next.val);
// Break cycle before exit for deterministic RC
r1.next = (null as unknown) as RingNode;
r1.prev = (null as unknown) as RingNode;
r2.next = (null as unknown) as RingNode;
r2.prev = (null as unknown) as RingNode;

// `&&` with always-truthy Sum (ArrayLike<number> | null)
function checkHoles(holes: ArrayLike<number> | null | undefined): number {
  const has = holes && holes.length;
  return has ? has : 0;
}
console.log("holes:", checkHoles(null), checkHoles(undefined), checkHoles([4, 8]), checkHoles(new Uint32Array([1, 2, 3])));
