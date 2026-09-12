// What `x.wasm` imports: a memory the program made, and two functions it
// calls back into. Node resolves a module's import names as specifiers
// relative to the module, so `./env.ts` is the module name written in the
// binary, and these three are the names under it.
export const memory = new WebAssembly.Memory({ initial: 1 });

export function log(x: number): void {
  console.log("log:" + x);
}

export function scale(x: number): number {
  return x * 1.5;
}
