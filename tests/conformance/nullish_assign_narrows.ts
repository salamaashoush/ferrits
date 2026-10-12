// `x ??= a ?? b` and `x ||= a ?? b` leave `x` what the right side answers.
// The `??` on the right is an expression of its own and not a continuation
// of the assignment's test, so every path through it reaches the store.
function raise(message: string): never {
  throw new Error(message);
}

function read(n: number): Uint8Array | undefined {
  return n > 0 ? new Uint8Array(n) : undefined;
}

function make(n: number): Uint8Array {
  return new Uint8Array(n);
}

function orRaise(size: number): Uint8Array {
  let whole: Uint8Array | undefined;
  whole ??= read(size) ?? raise("changed");
  return whole;
}

function orMake(size: number): Uint8Array {
  let whole: Uint8Array | undefined;
  whole ??= read(size) ?? make(1);
  return whole;
}

function truthy(size: number): Uint8Array {
  let whole: Uint8Array | undefined;
  whole ||= read(size) ?? raise("changed");
  return whole;
}

function holder(size: number): { bytes: Uint8Array } {
  let whole: Uint8Array | undefined;
  return {
    get bytes() {
      whole ??= read(size) ?? raise("changed");
      return whole;
    },
  };
}

console.log(orRaise(2).length, orMake(0).length, truthy(3).length, holder(4).bytes.length);
try {
  orRaise(0);
} catch (e) {
  console.log((e as Error).message);
}
