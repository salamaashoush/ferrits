// tsc-rejects: TS18046
// tsllvm-refuses: `unknown` is not callable
function callUnknown(value: unknown): unknown {
  return value();
}

console.log(callUnknown(() => 42));
