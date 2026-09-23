// An `unknown` copied by `structuredClone` and across a port: the copy is
// read off the value, what a container holds is what it said it held, two
// slots holding one object arrive holding one copy, and a function is
// `DataCloneError`.
import { MessageChannel } from "node:worker_threads";

interface Point {
  x: number;
  y: number;
}

interface Sample {
  x: number;
  y: number;
}

const doc: unknown = JSON.parse('{"a":[1,"two",true,null,{"b":2.5}],"c":"text"}');
const copy = structuredClone(doc);
console.log(JSON.stringify(copy), copy === doc);

const numbers: unknown = [1.5, 2, 3];
const words: unknown = ["x", "y"];
const counts: Record<string, number> = { a: 1, b: 2 };
const record: unknown = counts;
console.log(JSON.stringify(structuredClone(numbers)), JSON.stringify(structuredClone(words)));
console.log(JSON.stringify(structuredClone(record)));

const point: Point = { x: 3, y: 4 };
const boxed: unknown = point;
const back = structuredClone(boxed) as Point;
back.x = 30;
console.log(back.x, back.y, point.x);
const sample = boxed as Sample;
console.log(sample.x + sample.y);

const shared = { n: 1 };
const twice: unknown = [shared, shared];
const t = structuredClone(twice);
if (Array.isArray(t)) console.log(t[0] === t[1], t[0] === shared);

try {
  const f: unknown = { run: () => 1 };
  structuredClone(f);
  console.log("cloned a function");
} catch (e) {
  console.log((e as Error).name);
}

const channel = new MessageChannel();
channel.port2.on("message", (v: unknown) => {
  console.log("port", JSON.stringify(v));
  channel.port2.close();
});
channel.port1.postMessage(doc);
