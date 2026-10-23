// `f.apply(t, list)` hands each call the arguments the list holds, and each
// call's rest is its own: one that writes to it or keeps it does not change
// what the next call through the same list is handed, nor what the caller
// reads after, whether the list is the caller's rest or an array it built.
type Fn = (...args: any[]) => unknown;

const kept: unknown[][] = [];
const listeners: Fn[] = [
  (...args: any[]) => {
    args[0] = "written";
    args.push("pushed");
    return args.length;
  },
  (...args: any[]) => {
    kept.push(args);
    return args.length;
  },
  (a: number, b: string) => `${a}:${b}`,
  async (...args: any[]) => {
    await null;
    return `later ${args.join(",")}`;
  },
  function* (...args: any[]): Generator<unknown> {
    yield args[0];
    yield args.length;
  } as unknown as Fn,
];

function forward(...args: any[]): unknown[] {
  const out: unknown[] = [];
  for (const f of listeners) out.push(f.apply(undefined, args));
  out.push(args.join(","));
  return out;
}

const answers = forward(1, "b");
console.log(answers[0], answers[1], answers[2], answers[5]);
const gen = answers[4] as Generator<unknown>;
console.log(gen.next().value, gen.next().value);
const built: any[] = [7, "x"];
const again = listeners.map((f) => f.apply(undefined, built));
console.log(again[0], again[2], built.join(","));
built[0] = 8;
console.log(kept.map((k) => k.join(",")).join(" | "));
(answers[3] as Promise<string>).then((s) => console.log(s));
