// ferrits-refuses: is declared and nothing gives it a body
//
// The same declaration with nothing behind it, which `tsc --strict` accepts
// and both engines throw on: `TypeError: [1,2,3].last is not a function`. So
// the declaration alone cannot register an extension, and refusing at the call
// is what node does one step later.
declare global {
  interface Array<T> {
    last(): T | undefined;
  }
}

console.log([1, 2, 3].last());

export {};
