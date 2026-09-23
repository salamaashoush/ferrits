// `catch` answers `Promise<T | U>`: the handler's own answer beside what the
// promise settles with, `undefined` for a handler that answers nothing, and
// a `Promise.reject<T>` settles as a `Promise<T>` does.
class Box {
  v = 7;
}

async function main(): Promise<void> {
  const ok = await Promise.resolve(new Box()).catch(() => null);
  console.log(ok === null ? "null" : ok.v);
  const bad = await Promise.reject<Box>(new Error("x")).catch(() => null);
  console.log(bad === null ? "null" : bad.v);
  const n = await Promise.resolve(5).catch(() => "failed");
  console.log(typeof n, n);
  const s = await Promise.reject<number>(new Error("y")).catch((e: Error) => e.message);
  console.log(typeof s, s);
  const quiet = await Promise.reject<number>(new Error("z")).catch(() => {});
  console.log(quiet === undefined ? "undefined" : quiet);
  const loud = await Promise.resolve(9).catch(() => {});
  console.log(loud);
  const v = await Promise.resolve().catch(() => 3);
  console.log(v === undefined ? "undefined" : v);
  const w = await new Promise<void>((_, reject) => reject(new Error("q"))).catch(() => 3);
  console.log(w);
}

void main();
