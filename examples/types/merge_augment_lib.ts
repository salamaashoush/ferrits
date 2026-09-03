// The module `merge_augment_types.ts` augments. On its own it declares an
// interface and a function that answers one, which is what a package a program
// adds a field to looks like from the inside.
export interface Request {
  url: string;
}

export function make(): Request {
  return { url: "/" };
}
