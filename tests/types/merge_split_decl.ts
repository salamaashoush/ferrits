// ferrits-refuses: is declared and nothing gives it a body
//
// The declaration half on its own, which is what a `@types/` package ships.
// Compiled alone it is a promise with nothing behind it, and refusing it is
// what node does one step later. `merge_split_impl.ts` is the other half and
// `merge_split_main.ts` is a program that has both.
declare global {
  interface Array<T> {
    head(): T | undefined;
  }
  interface String {
    shout(): string;
  }
}

export const declared = true;
