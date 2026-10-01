// What a position says reaches what is written in it: a parameter's default
// naming a `const` declared below it, the result an `async` body declares
// reaching the promise it awaits, a `flatMap` callback answering a list, and
// a chain over the module `globalThis` holds.

function quote(arg: string, win = WIN, batch = false): string {
  return win ? `"${arg}"` : batch ? arg : `'${arg}'`;
}
const WIN = globalThis.process?.platform === "win32";

async function doubled(n: number): Promise<number> {
  return await new Promise((resolve) => setTimeout(() => resolve(n * 2), 1));
}

const levels: Set<string>[] = [new Set(["a", "b"]), new Set(["c"])];
const flat: string[] = levels.flatMap((level) => [...level]);
const lengths: number[] = flat.flatMap((s) => s.length);

console.log(quote("a"), quote("b", true), quote("c", false, true));
console.log(flat, lengths, typeof globalThis.process?.platform);
doubled(4).then((v) => console.log(v));
