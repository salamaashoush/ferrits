// `resolve` kept past the executor and called later, for a promise whose value
// may be absent. `M | undefined` is held as a pointer, and its resolver has to
// take it as one: through the thunk for doubles the promise never owned the
// object, and the `await` read it after it was freed, which is how a manifest
// crossing upm's registry worker came back without its name.
interface M {
  name: string;
  n?: number;
  tags?: string[];
}

let job: ((m: M | undefined) => void) | undefined;
function ask(): Promise<M | undefined> {
  return new Promise((resolve) => {
    job = resolve;
  });
}

const first = ask();
job!({ name: "a", n: 1, tags: ["x"] });
const a = await first;
console.log(a?.name, a?.n, a?.tags);

const second = ask();
job!(JSON.parse('{"name":"b"}') as M);
console.log((await second)?.name);

const third = ask();
job!(undefined);
console.log(await third);

const pending = new Map<number, (m: M | undefined) => void>();
const queued = [0, 1, 2].map(
  (id) => new Promise<M | undefined>((resolve) => pending.set(id, resolve)),
);
for (const [id, settle] of pending) settle(id === 1 ? undefined : { name: `m${id}`, n: id });
for (const m of await Promise.all(queued)) console.log(m?.name ?? "none", m?.n);

let text: ((s: string | undefined) => void) | undefined;
const s = new Promise<string | undefined>((resolve) => {
  text = resolve;
});
text!("kept " + String(Date.now() > 0));
console.log(await s);

let list: ((v: number[] | undefined) => void) | undefined;
const l = new Promise<number[] | undefined>((resolve) => {
  list = resolve;
});
list!([1, 2, 3]);
console.log(await l);

let num: ((v: number | undefined) => void) | undefined;
const n = new Promise<number | undefined>((resolve) => {
  num = resolve;
});
num!(4.5);
console.log(await n);

let flag: ((v: boolean | undefined) => void) | undefined;
const f = new Promise<boolean | undefined>((resolve) => {
  flag = resolve;
});
flag!(true);
console.log(await f);

export {};
